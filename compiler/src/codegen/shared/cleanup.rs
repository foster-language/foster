//! Bind explicit cleanup obligations across calls, including linked code.
mod facts;
use crate::codegen::cleanup::CleanupPlan;
pub use facts::{CleanupEffect, CleanupFacts, CleanupOperation, Selector, ValueCleanup};
use std::collections::{HashMap, HashSet, VecDeque};

use super::SharedProgram;
use crate::codegen::ir;
use crate::error::FosterError;
use crate::hir::FunctionId;
use crate::types::{DEINIT_SLOT, NominalTypeId};

type Node = usize;
type Allocation = Node;
type Instance = usize;

struct Invocation {
    function: FunctionId,
    parent: Option<Instance>,
    result: Option<Node>,
    arguments: Vec<Node>,
    scheduled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Value(Instance, ir::Value),
    Result(Instance),
    Field(Allocation, Selector),
    Singleton(Item),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct StoragePlace {
    slot: Node,
    owners: Vec<Allocation>,
}

struct Obligation {
    item: Option<NominalTypeId>,
    plan: CleanupPlan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Item {
    Allocation(Allocation),
    Callable(FunctionId, Allocation),
    Future(Node),
    Reference(usize),
    Plain,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Action {
    Enter(Instance),
    Load(
        Selector,
        Node,
        bool,
        Vec<Allocation>,
        Option<crate::hir::RecordId>,
    ),
    Store(Selector, Node),
    StoreAddress(Node),
    Whole(Node),
    Read(Node),
    Take(Node),
    Invoke(Instance, Vec<Node>, Node),
    Dispatch(
        Instance,
        crate::types::DispatchSlot,
        Vec<Node>,
        Node,
        Option<Node>,
    ),
    Await(Node),
}

/// Ownership checking stays cheap for packages without a destructor or extraction.
/// Imported consuming helpers are checked after their portable code is linked.
pub(crate) fn requires_validation(compilation: &crate::compiler::Compilation) -> bool {
    let has_destructor = compilation
        .types
        .dispatch
        .keys()
        .any(|(_, slot)| *slot == DEINIT_SLOT)
        || compilation.package.libraries.iter().any(|library| {
            library
                .code
                .metadata
                .dispatch
                .keys()
                .any(|(_, slot)| *slot == DEINIT_SLOT)
        });
    if !has_destructor {
        return false;
    }
    let transfers = compilation.ownership.functions.values().any(|function| {
        function
            .blocks
            .iter()
            .flat_map(|block| &block.operations)
            .any(|operation| {
                matches!(operation, crate::ownership::Operation::Use {
                place, mode: crate::ownership::UseMode::Move, ..
            } if !place.projections.is_empty())
                    || matches!(
                        operation,
                        crate::ownership::Operation::Invalidate {
                            kind: crate::ownership::InvalidationKind::Consume,
                            ..
                        }
                    )
            })
    });
    transfers
        || compilation.hir.expressions.iter().any(|(_, expression)| {
            let crate::hir::Expr::Call { callee, .. } = expression else {
                return false;
            };
            compilation
                .types
                .resolved_function_for_callee(*callee)
                .filter(|function| compilation.hir.external_functions.contains_key(function))
                .and_then(|function| compilation.types.function_type(function))
                .is_some_and(|signature| {
                    signature
                        .parameters
                        .iter()
                        .any(|parameter| parameter.mode == crate::ast::ParameterMode::Consume)
                        || signature
                            .effects
                            .iter()
                            .any(|effect| effect.kind == crate::ast::EffectKind::Consume)
                })
        })
}
/// Unknown library parameters cannot introduce a known destructor item. Start
/// library analysis only from functions that can create one (or call its factory);
/// clients supply their own original items when the library is linked later.
fn original_item_origins(shared: &SharedProgram) -> HashSet<FunctionId> {
    let mut callers = HashMap::<FunctionId, Vec<FunctionId>>::new();
    let mut candidates = HashMap::<crate::types::DispatchSlot, Vec<FunctionId>>::new();
    for ((_, slot), function) in &shared.metadata().dispatch {
        candidates.entry(*slot).or_default().push(*function);
    }
    let mut origins = HashSet::new();
    for function in shared.functions().keys() {
        let facts = shared.cleanup(*function);
        for effect in facts.effects() {
            match &effect.operation {
                CleanupOperation::Create { destination, .. }
                    if facts.plan(*destination).requires_complete_item() =>
                {
                    origins.insert(*function);
                }
                CleanupOperation::Call {
                    function: target, ..
                }
                | CleanupOperation::Closure {
                    function: target, ..
                }
                | CleanupOperation::Remote {
                    function: target, ..
                } => {
                    callers.entry(*target).or_default().push(*function);
                }
                CleanupOperation::Dispatch { slot, .. } => {
                    for target in candidates.get(slot).into_iter().flatten() {
                        callers.entry(*target).or_default().push(*function);
                    }
                }
                _ => {}
            }
        }
    }
    let mut pending = origins.iter().copied().collect::<VecDeque<_>>();
    while let Some(function) = pending.pop_front() {
        for caller in callers.get(&function).into_iter().flatten() {
            if origins.insert(*caller) {
                pending.push_back(*caller);
            }
        }
    }
    origins
}

pub(crate) fn verify(
    shared: &SharedProgram,
    compilation: &crate::compiler::Compilation,
) -> Result<(), FosterError> {
    if !shared
        .metadata()
        .dispatch
        .keys()
        .any(|(_, slot)| *slot == DEINIT_SLOT)
    {
        return Ok(());
    }
    let mut graph = Graph {
        shared,
        nodes: HashMap::new(),
        values: Vec::new(),
        edges: Vec::new(),
        actions: Vec::new(),
        queue: VecDeque::new(),

        obligations: HashMap::new(),
        calls: HashMap::new(),
        invocations: Vec::new(),
        pending: VecDeque::new(),
        moves: Vec::new(),
        built: HashSet::new(),
        places: Vec::new(),
        place_ids: HashMap::new(),
        installed: HashSet::new(),
        plain_parents: HashMap::new(),
        plain_projections: HashSet::new(),
    };
    let origins = original_item_origins(shared);
    let mut roots = compilation
        .hir
        .functions
        .iter()
        .filter_map(|(id, definition)| {
            let module = &compilation.hir.modules[definition.module].name;
            compilation
                .package
                .modules
                .get(module)
                .is_some_and(|module| module.origin == crate::package::ModuleOrigin::Input)
                .then_some(id)
                .filter(|id| origins.contains(id))
        })
        .collect::<Vec<_>>();
    roots.extend(shared.metadata().main.filter(|main| origins.contains(main)));
    roots.sort();
    roots.dedup();
    if let Some(main) = shared.metadata().main.filter(|main| origins.contains(main)) {
        roots.retain(|function| *function != main);
        roots.insert(0, main);
    }
    for function in roots {
        if shared.functions().contains_key(&function) && !graph.built.contains(&function) {
            graph.enter(function, None, Vec::new());
            graph.solve()?;
        }
    }
    let mut moves = std::mem::take(&mut graph.moves);
    moves.sort_by_key(|(instance, _, span)| {
        (graph.invocations[*instance].function, span.start, *instance)
    });
    for (instance, source, span) in moves {
        let function = graph.invocations[instance].function;
        let mut owners = graph.values[source]
            .iter()
            .filter_map(|item| {
                let Item::Reference(place) = item else {
                    return None;
                };
                Some(
                    graph.places[*place]
                        .owners
                        .iter()
                        .filter_map(|owner| graph.obligations.get(owner))
                        .filter(|obligation| obligation.plan.requires_complete_item())
                        .filter_map(|obligation| obligation.item),
                )
            })
            .flatten()
            .collect::<Vec<_>>();
        owners.sort();
        if let Some(owner) = owners.first() {
            let name = match owner {
                NominalTypeId::Record(record) => shared.metadata().records[record].name.to_string(),
                NominalTypeId::Variant(variant) => shared
                    .metadata()
                    .variants
                    .values()
                    .find(|case| case.parent == *variant)
                    .map(|case| case.type_name.to_string())
                    .unwrap_or_else(|| "enum".into()),
            };
            let mut error = FosterError::runtime("cannot move a field or payload out of a value with deinit; copy it or move the whole value")
                .with_primary_label(span, "the original item's deinit needs the complete value")
                .with_note(format!("The contract view can contain an original `{name}` item with deinit. Passing or returning it through a contract preserves its cleanup obligations."))
                .with_note(format!("Partial move in `{}`.", shared.program().functions[&function].name))
                .with_help("copy the selected value if it supports copying, or move the whole item");
            // An imported helper has no editable source body in this package.
            // Follow the analyzed call edges to explain the failure at its caller.
            let mut current = instance;
            let mut span = error.labels[0].range.clone();
            loop {
                let invocation = &graph.invocations[current];
                if let Some((_, definition)) = compilation
                    .hir
                    .functions
                    .iter()
                    .find(|(id, _)| *id == invocation.function)
                {
                    let module = &compilation.hir.modules[definition.module].name;
                    if compilation
                        .package
                        .modules
                        .get(module)
                        .is_some_and(|module| module.origin == crate::package::ModuleOrigin::Input)
                    {
                        error = error.with_source_module(module.clone());
                        error.labels[0].range = span;
                        break;
                    }
                }
                let (Some(parent), Some(result)) = (invocation.parent, invocation.result) else {
                    break;
                };
                if let Some((Key::Value(_, value), _)) =
                    graph.nodes.iter().find(|(_, node)| **node == result)
                    && let Some(entry) = shared.functions()[&graph.invocations[parent].function]
                        .blocks
                        .iter()
                        .flat_map(|block| &block.instructions)
                        .find(|entry| entry.instruction.destinations().contains(value))
                {
                    span = entry.span.clone();
                }
                current = parent;
            }
            return Err(error);
        }
    }
    Ok(())
}

struct Graph<'a> {
    shared: &'a SharedProgram,
    nodes: HashMap<Key, Node>,
    values: Vec<HashSet<Item>>,
    edges: Vec<HashSet<Node>>,
    actions: Vec<Vec<Action>>,
    queue: VecDeque<(Node, Item)>,

    obligations: HashMap<Allocation, Obligation>,
    calls: HashMap<(Instance, FunctionId, Node), Instance>,
    invocations: Vec<Invocation>,
    pending: VecDeque<Instance>,
    moves: Vec<(Instance, Node, std::ops::Range<usize>)>,
    built: HashSet<FunctionId>,
    places: Vec<StoragePlace>,
    place_ids: HashMap<StoragePlace, usize>,
    installed: HashSet<(Node, Action)>,
    plain_parents: HashMap<Node, Node>,
    plain_projections: HashSet<(Node, Node, Selector, Option<crate::hir::RecordId>)>,
}

impl Graph<'_> {
    fn fresh(&mut self) -> Node {
        let node = self.values.len();
        self.values.push(HashSet::new());
        self.edges.push(HashSet::new());
        self.actions.push(Vec::new());
        node
    }
    fn node(&mut self, key: Key) -> Node {
        if let Some(node) = self.nodes.get(&key) {
            return *node;
        }
        let node = self.fresh();
        self.nodes.insert(key, node);
        node
    }
    fn value(&mut self, function: Instance, value: ir::Value) -> Node {
        self.node(Key::Value(function, value))
    }
    fn seed(&mut self, node: Node, item: Item) {
        if self.values[node].insert(item) {
            self.queue.push_back((node, item));
        }
    }
    fn edge(&mut self, source: Node, destination: Node) {
        if self.edges[source].insert(destination) {
            for item in self.values[source].clone() {
                self.seed(destination, item);
            }
        }
    }
    fn action(&mut self, source: Node, action: Action) {
        if !self.installed.insert((source, action.clone())) {
            return;
        }
        self.actions[source].push(action.clone());
        for item in self.values[source].clone() {
            self.apply(source, &action, item);
        }
    }
    fn field(&mut self, allocation: Allocation, selector: Selector) -> Node {
        let node = self.node(Key::Field(allocation, selector.clone()));
        if matches!(selector, Selector::Index(_)) {
            let elements = self.node(Key::Field(allocation, Selector::Elements));
            self.edge(node, elements);
        }
        node
    }
    fn plain_field(
        &mut self,
        source: Node,
        selector: Selector,
        destination: Node,
        expected: Option<crate::hir::RecordId>,
    ) -> Node {
        // Unknown recursive input has no allocation identity to stop field-path
        // expansion. Fold only a repeated projection site in its own ancestry;
        // different roots and finite, distinct projection sites stay separate.
        let mut ancestor = source;
        while let Some(parent) = self.plain_parents.get(&ancestor).copied() {
            if self
                .plain_projections
                .contains(&(ancestor, destination, selector.clone(), expected))
            {
                return ancestor;
            }
            ancestor = parent;
        }
        let field = self.field(source, selector.clone());
        self.plain_parents.entry(field).or_insert(source);
        self.plain_projections
            .insert((field, destination, selector, expected));
        field
    }
    fn load(&mut self, source: Node, selector: Selector, destination: Node, borrow: bool) {
        self.action(
            source,
            Action::Load(selector, destination, borrow, Vec::new(), None),
        );
    }

    fn reference(&mut self, slot: Node, mut owners: Vec<Allocation>) -> Item {
        // Ancestors matter here only when extracting through this reference
        // would leave their deinit an incomplete item. Contents-only ancestors
        // impose no such restriction; retaining every combination of them makes
        // recursive projection graphs grow without adding cleanup evidence.
        owners.retain(|owner| {
            self.obligations
                .get(owner)
                .is_some_and(|obligation| obligation.plan.requires_complete_item())
        });
        owners.sort_unstable();
        owners.dedup();
        let place = StoragePlace { slot, owners };
        let id = if let Some(id) = self.place_ids.get(&place) {
            *id
        } else {
            let id = self.places.len();
            self.places.push(place.clone());
            self.place_ids.insert(place, id);
            id
        };
        Item::Reference(id)
    }

    fn singleton(&mut self, item: Item) -> Node {
        let node = self.node(Key::Singleton(item));
        self.seed(node, item);
        node
    }
    fn enter(
        &mut self,
        function: FunctionId,
        parent: Option<Instance>,
        arguments: Vec<Node>,
    ) -> Instance {
        let instance = self.invocations.len();
        self.invocations.push(Invocation {
            function,
            parent,
            result: None,
            arguments: arguments.clone(),
            scheduled: false,
        });
        for argument in arguments {
            self.action(argument, Action::Enter(instance));
        }
        self.schedule(instance);
        instance
    }
    fn schedule(&mut self, instance: Instance) {
        let invocation = &mut self.invocations[instance];
        if !invocation.scheduled
            && invocation
                .arguments
                .iter()
                .all(|argument| !self.values[*argument].is_empty())
        {
            invocation.scheduled = true;
            self.pending.push_back(instance);
        }
    }
    fn build(&mut self, instance: Instance) -> Result<(), FosterError> {
        let function = self.invocations[instance].function;
        self.built.insert(function);
        if !self.shared.functions().contains_key(&function) {
            return Ok(());
        }
        for effect in self.shared.cleanup(function).effects() {
            if let CleanupOperation::Extract { source, .. } = effect.operation {
                let source = self.value(instance, source);
                self.moves.push((instance, source, effect.span.clone()));
            }
            self.operation(instance, &effect.operation);
        }
        Ok(())
    }
    fn call(
        &mut self,
        caller: Instance,
        function: FunctionId,
        arguments: &[Node],
        result: Node,
    ) -> Instance {
        // A loop can feed a fresh receiver allocation back to this same call.
        // Keep contexts per caller, target and result site, then propagate every
        // incoming argument into that context. Allocation-dependent keys unfold
        // such loops forever instead of reaching a dataflow fixed point.
        let key = (caller, function, result);
        let previous = self.calls.get(&key).copied();
        // Distinct invocations keep generic containers separate. Recursive calls
        // fold into their active ancestor so the finite analysis still converges.
        let mut ancestor = Some(caller);
        let mut recursive = None;
        while let Some(instance) = ancestor {
            if self.invocations[instance].function == function {
                recursive = Some(instance);
                break;
            }
            ancestor = self.invocations[instance].parent;
        }
        let instance = previous
            .or(recursive)
            .unwrap_or_else(|| self.enter(function, Some(caller), arguments.to_vec()));
        if previous.is_none() && recursive.is_none() {
            self.invocations[instance].result = Some(result);
        }
        self.calls.insert(key, instance);
        if let Some(body) = self.shared.functions().get(&function) {
            for (argument, parameter) in arguments.iter().zip(&body.parameters) {
                let parameter = self.value(instance, *parameter);
                self.edge(*argument, parameter);
            }
            let returned = self.node(Key::Result(instance));
            self.edge(returned, result);
        }
        instance
    }
    fn captures(&mut self, instance: Instance, sources: &[Node]) {
        let function = self.invocations[instance].function;
        if let Some(body) = self.shared.functions().get(&function) {
            for (source, capture) in sources.iter().zip(&body.captures) {
                let destination = self.value(instance, capture.value);
                self.edge(*source, destination);
            }
        }
    }
    fn nominal(&self, allocation: Allocation) -> Option<NominalTypeId> {
        self.obligations
            .get(&allocation)
            .and_then(|obligation| obligation.item)
    }
    fn own(&mut self, allocation: Allocation, item: Option<NominalTypeId>, plan: CleanupPlan) {
        self.obligations
            .insert(allocation, Obligation { item, plan });
        self.seed(allocation, Item::Allocation(allocation));
    }
    fn operation(&mut self, instance: Instance, operation: &CleanupOperation) {
        use CleanupOperation as C;
        let node = |this: &mut Self, value| this.value(instance, value);
        match operation {
            C::Opaque(destination) => {
                let destination = node(self, *destination);
                self.seed(destination, Item::Plain);
            }
            C::Create {
                destination,
                item,
                fields,
            } => {
                let plan = self
                    .shared
                    .cleanup(self.invocations[instance].function)
                    .plan(*destination);
                let allocation = node(self, *destination);
                self.own(allocation, *item, plan);
                for (selector, source) in fields {
                    let source = node(self, *source);
                    let field = self.field(allocation, selector.clone());
                    self.edge(source, field);
                }
            }
            C::Transfer {
                destination,
                source,
                previous,
            } => {
                let source = node(self, *source);
                let destination = node(self, *destination);
                self.edge(source, destination);
                if let Some(previous) = previous {
                    let previous = node(self, *previous);
                    self.action(previous, Action::StoreAddress(source));
                }
            }
            C::Borrow {
                destination,
                source,
            } => {
                let source = node(self, *source);
                let destination = node(self, *destination);
                self.action(source, Action::Whole(destination));
            }
            C::Extract {
                destination,
                source,
            } => {
                let source = node(self, *source);
                let destination = node(self, *destination);
                self.action(source, Action::Take(destination));
            }
            C::Project {
                destination,
                source,
                selector,
                borrowed,
                expected,
            } => {
                let source = node(self, *source);
                let destination = node(self, *destination);
                self.action(
                    source,
                    Action::Load(
                        selector.clone(),
                        destination,
                        *borrowed,
                        Vec::new(),
                        *expected,
                    ),
                );
            }
            C::Store {
                source,
                object,
                selector,
            } => {
                let source = node(self, *source);
                let object = node(self, *object);
                self.action(object, Action::Store(selector.clone(), source));
            }
            C::Tail {
                destination,
                source,
            } => {
                let source = node(self, *source);
                let destination = node(self, *destination);
                self.own(destination, None, CleanupPlan::Contents);
                let contents = self.field(destination, Selector::Index(None));
                self.load(source, Selector::Elements, contents, false);
            }
            C::Concat {
                destination,
                sources,
            } => {
                let destination = node(self, *destination);
                self.own(destination, None, CleanupPlan::Contents);
                let contents = self.field(destination, Selector::Index(None));
                for source in sources {
                    let source = node(self, *source);
                    self.load(source, Selector::Elements, contents, false);
                }
            }
            C::Call {
                destination,
                function,
                arguments,
                captures,
            } => {
                let arguments = arguments
                    .iter()
                    .map(|value| node(self, *value))
                    .collect::<Vec<_>>();
                let destination = node(self, *destination);
                let invoked = self.call(instance, *function, &arguments, destination);
                let captures = captures
                    .iter()
                    .map(|(mode, value)| {
                        let source = node(self, *value);
                        if *mode == crate::hir::CaptureMode::Ref {
                            let captured = self.fresh();
                            self.action(source, Action::Whole(captured));
                            captured
                        } else {
                            source
                        }
                    })
                    .collect::<Vec<_>>();
                self.captures(invoked, &captures);
            }
            C::Dispatch {
                destination,
                receiver,
                slot,
                arguments,
            } => {
                let arguments = arguments.iter().map(|value| node(self, *value)).collect();
                let receiver = node(self, *receiver);
                let destination = node(self, *destination);
                self.action(
                    receiver,
                    Action::Dispatch(instance, *slot, arguments, destination, None),
                );
            }
            C::Closure {
                destination,
                function,
                captures,
            } => {
                let allocation = node(self, *destination);
                self.obligations.insert(
                    allocation,
                    Obligation {
                        item: None,
                        plan: CleanupPlan::Contents,
                    },
                );
                self.seed(allocation, Item::Callable(*function, allocation));
                for (index, (mode, source)) in captures.iter().enumerate() {
                    let source = node(self, *source);
                    let field = self.field(allocation, Selector::Capture(index));
                    match mode {
                        crate::hir::CaptureMode::Copy => self.action(
                            source,
                            Action::Dispatch(
                                instance,
                                crate::types::COPY_SLOT,
                                Vec::new(),
                                field,
                                None,
                            ),
                        ),
                        crate::hir::CaptureMode::Ref => self.action(source, Action::Whole(field)),
                        _ => self.edge(source, field),
                    }
                }
            }
            C::Invoke {
                destination,
                callee,
                arguments,
            } => {
                let arguments = arguments.iter().map(|value| node(self, *value)).collect();
                let callee = node(self, *callee);
                let destination = node(self, *destination);
                self.action(callee, Action::Invoke(instance, arguments, destination));
            }
            C::Pattern {
                subject,
                bindings,
                borrowed,
            } => {
                let subject = node(self, *subject);
                for (destination, path) in bindings {
                    let mut source = subject;
                    for selector in path {
                        let projected = self.fresh();
                        self.load(source, selector.clone(), projected, *borrowed);
                        source = projected;
                    }
                    let destination = node(self, *destination);
                    self.edge(source, destination);
                }
            }
            C::Remote {
                destination,
                function,
                arguments,
                result,
                plan,
            } => {
                let arguments = arguments
                    .iter()
                    .map(|value| node(self, *value))
                    .collect::<Vec<_>>();
                let returned = self.fresh();
                self.call(instance, *function, &arguments, returned);
                let outcome = self.fresh();
                self.own(outcome, *result, *plan);
                let payload = self.field(outcome, Selector::Index(Some(0)));
                self.edge(returned, payload);
                let destination = node(self, *destination);
                self.seed(destination, Item::Future(outcome));
            }
            C::Await {
                destination,
                source,
            } => {
                let source = node(self, *source);
                let destination = node(self, *destination);
                self.action(source, Action::Await(destination));
            }
            C::Return(source) => {
                let source = node(self, *source);
                let returned = self.node(Key::Result(instance));
                self.edge(source, returned);
            }
            C::Edge { arguments, .. } => {
                for (source, destination) in arguments {
                    let source = node(self, *source);
                    let destination = node(self, *destination);
                    self.edge(source, destination);
                }
            }
            C::Release(_) => {} // The existing ownership CFG checks releases and consumed places.
        }
    }
    fn solve(&mut self) -> Result<(), FosterError> {
        #[cfg(test)]
        let trace = std::env::var_os("FOSTER_CLEANUP_TRACE").is_some();
        #[cfg(test)]
        let mut steps = 0usize;
        while !self.pending.is_empty() || !self.queue.is_empty() {
            #[cfg(test)]
            {
                steps += 1;
                if trace && steps % 5000 == 0 {
                    let mut counts = HashMap::new();
                    for invocation in &self.invocations {
                        *counts.entry(invocation.function).or_insert(0usize) += 1;
                    }
                    let mut counts = counts.into_iter().collect::<Vec<_>>();
                    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
                    let top = counts
                        .iter()
                        .take(5)
                        .map(|(function, count)| {
                            (
                                self.shared
                                    .functions()
                                    .get(function)
                                    .map(|f| f.name.as_str())
                                    .unwrap_or("<intrinsic>"),
                                *count,
                            )
                        })
                        .collect::<Vec<_>>();
                    eprintln!("cleanup steps={steps} nodes={} calls={} invocations={} places={} fields_without_owner={} max_actions={} max_values={} queue={} top={top:?}", self.values.len(), self.calls.len(), self.invocations.len(), self.places.len(), self.nodes.keys().filter(|key| matches!(key, Key::Field(owner, _) if !self.obligations.contains_key(owner))).count(), self.actions.iter().map(Vec::len).max().unwrap_or(0), self.values.iter().map(HashSet::len).max().unwrap_or(0), self.queue.len());
                }
            }
            if let Some(instance) = self.pending.pop_front() {
                self.build(instance)?;
                continue;
            }
            let (node, item) = self.queue.pop_front().unwrap();
            crate::compiler::cancellation::check()?;
            for destination in self.edges[node].clone() {
                self.seed(destination, item);
            }
            for action in self.actions[node].clone() {
                self.apply(node, &action, item);
            }
        }
        Ok(())
    }

    fn apply(&mut self, node: Node, action: &Action, item: Item) {
        match (action, item) {
            (Action::Enter(instance), _) => self.schedule(*instance),
            (Action::Load(selector, destination, borrow, owners, expected), Item::Plain) => {
                if *borrow {
                    let field = self.plain_field(node, selector.clone(), *destination, *expected);
                    self.seed(field, Item::Plain);
                    let reference = self.reference(field, owners.clone());
                    self.seed(*destination, reference);
                } else {
                    self.seed(*destination, Item::Plain);
                }
            }
            (Action::Load(selector, destination, borrow, _, expected), Item::Reference(place)) => {
                let place = self.places[place].clone();
                self.action(
                    place.slot,
                    Action::Load(
                        selector.clone(),
                        *destination,
                        *borrow,
                        place.owners,
                        *expected,
                    ),
                );
            }
            (
                Action::Load(selector, destination, borrow, owners, expected),
                Item::Allocation(allocation),
            ) => {
                if let Some(expected) = expected
                    && let Some(NominalTypeId::Record(actual)) = self.nominal(allocation)
                    && !self.shared.metadata().records[expected]
                        .fields()
                        .iter()
                        .all(|field| {
                            self.shared.metadata().records[&actual]
                                .fields()
                                .iter()
                                .any(|actual| actual.name == field.name)
                        })
                {
                    return;
                }
                let list = match self.nominal(allocation) {
                    None => true,
                    Some(NominalTypeId::Record(record)) => {
                        Some(record) == self.shared.metadata().list_record
                    }
                    _ => false,
                };
                if list && *selector == Selector::Field("rest".into()) {
                    self.seed(*destination, Item::Allocation(*destination));
                    let contents = self.field(allocation, Selector::Elements);
                    let field = self.field(*destination, Selector::Index(None));
                    self.edge(contents, field);
                    return;
                }
                let selected = match selector {
                    Selector::Index(None) => Selector::Elements,
                    Selector::Field(name) if list && name == "head" => Selector::Index(Some(0)),
                    selector => selector.clone(),
                };
                if let Selector::Field(name) = &selected
                    && let Some(NominalTypeId::Record(record)) = self.nominal(allocation)
                    && !self.shared.metadata().records[&record]
                        .fields()
                        .iter()
                        .any(|field| field.name == *name)
                {
                    return;
                }
                let field = self.field(allocation, selected.clone());
                let mut selected_fields = vec![field];
                if matches!(selected, Selector::Index(Some(_))) {
                    let unknown = self.field(allocation, Selector::Index(None));
                    selected_fields.push(unknown);
                }
                for field in selected_fields {
                    if *borrow {
                        let mut owners = owners.clone();
                        owners.push(allocation);
                        let reference = self.reference(field, owners);
                        self.seed(*destination, reference);
                    } else {
                        self.edge(field, *destination);
                    }
                }
            }
            (Action::Store(selector, source), Item::Reference(place)) => {
                self.action(
                    self.places[place].slot,
                    Action::Store(selector.clone(), *source),
                );
            }
            (Action::Store(selector, source), Item::Allocation(allocation)) => {
                let field = self.field(allocation, selector.clone());
                self.edge(*source, field);
            }
            (Action::StoreAddress(source), Item::Reference(place)) => {
                self.action(*source, Action::Read(self.places[place].slot));
            }
            (Action::Whole(destination), Item::Reference(_)) => self.seed(*destination, item),
            (Action::Whole(destination), _) => {
                let reference = self.reference(node, Vec::new());
                self.seed(*destination, reference);
            }
            (Action::Read(destination), Item::Reference(place)) => {
                self.action(self.places[place].slot, Action::Read(*destination));
            }
            (Action::Read(destination), _) => self.seed(*destination, item),
            (Action::Take(destination), Item::Reference(place)) => {
                self.edge(self.places[place].slot, *destination)
            }
            (Action::Take(destination), _) => self.seed(*destination, item),
            (Action::Await(destination), Item::Reference(place)) => {
                self.action(self.places[place].slot, Action::Await(*destination))
            }
            (Action::Await(destination), Item::Future(result)) => self.edge(result, *destination),
            (Action::Invoke(caller, arguments, result), Item::Reference(place)) => {
                self.action(
                    self.places[place].slot,
                    Action::Invoke(*caller, arguments.clone(), *result),
                );
            }
            (Action::Invoke(caller, arguments, result), Item::Callable(function, closure)) => {
                let count = self
                    .shared
                    .functions()
                    .get(&function)
                    .map_or(0, |body| body.captures.len());
                let captures = (0..count)
                    .map(|index| self.field(closure, Selector::Capture(index)))
                    .collect::<Vec<_>>();
                let invoked = self.call(*caller, function, arguments, *result);
                self.captures(invoked, &captures);
            }
            (
                Action::Dispatch(caller, slot, arguments, result, receiver),
                Item::Reference(place),
            ) => {
                let receiver = receiver.unwrap_or_else(|| self.singleton(item));
                self.action(
                    self.places[place].slot,
                    Action::Dispatch(*caller, *slot, arguments.clone(), *result, Some(receiver)),
                );
            }
            (
                Action::Dispatch(caller, slot, arguments, result, receiver),
                Item::Allocation(allocation),
            ) => {
                if let Some(nominal) = self.nominal(allocation)
                    && let Some(function) = self.shared.metadata().dispatch.get(&(nominal, *slot))
                {
                    let function = *function;
                    let receiver = receiver.unwrap_or_else(|| self.singleton(item));
                    let arguments = std::iter::once(receiver)
                        .chain(arguments.iter().copied())
                        .collect::<Vec<_>>();
                    self.call(*caller, function, &arguments, *result);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "manual full C binding tool verifier profile"]
    fn cbind_project_cleanup_profile() {
        use crate::package::{DependencySource, ProjectInputs, ProjectSource};
        struct Project(std::path::PathBuf);
        impl ProjectInputs for Project {
            fn source(&self) -> ProjectSource {
                ProjectSource {
                    name: "foster_cbind".into(),
                    root: self.0.clone(),
                    source_root: self.0.join("src"),
                    entry: "main.fos".into(),
                }
            }
            fn dependency_sources(&self) -> Result<Vec<DependencySource>, FosterError> {
                Ok(Vec::new())
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/cbind")
            .canonicalize()
            .unwrap();
        let start = std::time::Instant::now();
        let timeout = std::env::var("FOSTER_CLEANUP_TIMEOUT_SECONDS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(300);
        let result = crate::compiler::cancellation::scope(
            move || start.elapsed() > std::time::Duration::from_secs(timeout),
            || crate::check_project(&Project(root)),
        );
        assert!(result.is_ok(), "C binding check: {result:?}");
        println!("C binding verification completed in {:?}", start.elapsed());
    }

    fn empty_graph(shared: &SharedProgram) -> Graph<'_> {
        Graph {
            shared,
            nodes: HashMap::new(),
            values: Vec::new(),
            edges: Vec::new(),
            actions: Vec::new(),
            queue: VecDeque::new(),
            obligations: HashMap::new(),
            calls: HashMap::new(),
            invocations: Vec::new(),
            pending: VecDeque::new(),
            moves: Vec::new(),
            built: HashSet::new(),
            places: Vec::new(),
            place_ids: HashMap::new(),
            installed: HashSet::new(),
            plain_parents: HashMap::new(),
            plain_projections: HashSet::new(),
        }
    }

    #[test]
    fn call_sites_join_fresh_receivers_and_keep_distinct_results() {
        let compilation = crate::compile("type Receiver { value: Int }\nfunc cleanup_receiver_value(item: &Receiver) -> Int { item.value }\nfunc main() -> Int { cleanup_receiver_value(Receiver { value: 42 }) }").unwrap();
        let shared = compilation.shared_program(false).unwrap();
        let target = *shared
            .functions()
            .iter()
            .find(|(_, body)| body.name == "cleanup_receiver_value")
            .unwrap()
            .0;
        let mut graph = empty_graph(&shared);
        let caller = graph.enter(shared.metadata().main.unwrap(), None, Vec::new());
        let result = graph.fresh();
        let first = graph.fresh();
        graph.own(first, None, CleanupPlan::Contents);
        let first = graph.singleton(Item::Allocation(first));
        let invocation = graph.call(caller, target, &[first], result);
        for _ in 0..64 {
            let receiver = graph.fresh();
            graph.own(receiver, None, CleanupPlan::Contents);
            let argument = graph.singleton(Item::Allocation(receiver));
            assert_eq!(graph.call(caller, target, &[argument], result), invocation);
        }
        let parameter = graph.value(invocation, shared.functions()[&target].parameters[0]);
        assert_eq!(graph.values[parameter].len(), 65);
        let other_result = graph.fresh();
        assert_ne!(
            graph.call(caller, target, &[first], other_result),
            invocation
        );
        assert_eq!(graph.invocations.len(), 3);
    }

    #[test]
    fn unknown_projection_cycles_fold_without_merging_finite_paths_or_owners() {
        let compilation = crate::compile("func main() -> Int { 42 }").unwrap();
        let shared = compilation.shared_program(false).unwrap();
        let mut graph = empty_graph(&shared);
        let root = graph.fresh();
        let first_site = graph.fresh();
        let second_site = graph.fresh();
        let selector = Selector::Field("next".into());
        let first = graph.plain_field(root, selector.clone(), first_site, None);
        let second = graph.plain_field(first, selector.clone(), second_site, None);
        assert_ne!(first, second);
        assert_eq!(
            graph.plain_field(second, selector.clone(), second_site, None),
            second
        );
        let other_root = graph.fresh();
        assert_ne!(
            graph.plain_field(other_root, selector.clone(), first_site, None),
            first
        );
        let mut graph = empty_graph(&shared);
        let root = graph.fresh();
        let destination = graph.fresh();
        let owner = graph.fresh();
        graph.own(
            owner,
            None,
            CleanupPlan::Complete(shared.metadata().main.unwrap()),
        );
        graph.seed(root, Item::Plain);
        graph.action(
            root,
            Action::Load(selector, destination, true, vec![owner], None),
        );
        graph.edge(destination, root);
        let polls = std::rc::Rc::new(std::cell::Cell::new(0));
        let probe = polls.clone();
        crate::compiler::cancellation::scope(
            move || {
                probe.set(probe.get() + 1);
                probe.get() > 1000
            },
            || graph.solve(),
        )
        .unwrap();
        assert!(polls.get() < 1000);
        assert_eq!(graph.places.len(), 1);
        for place in &graph.places {
            assert_eq!(place.owners, [owner]);
        }
    }
    #[test]
    fn projection_histories_share_references_without_losing_destructor_ancestors() {
        let compilation = crate::compile("func main() -> Int { 42 }").unwrap();
        let shared = compilation.shared_program(false).unwrap();
        let mut graph = empty_graph(&shared);
        let slot = graph.fresh();
        let owner = graph.fresh();
        graph.own(
            owner,
            None,
            CleanupPlan::Complete(shared.metadata().main.unwrap()),
        );
        let original = graph.reference(slot, vec![owner]);
        let mut history = vec![owner];
        for _ in 0..64 {
            let plain = graph.fresh();
            graph.own(plain, None, CleanupPlan::Contents);
            history.push(plain);
            assert_eq!(graph.reference(slot, history.clone()), original);
        }
        assert_eq!(graph.places.len(), 1);
        let Item::Reference(place) = original else {
            unreachable!()
        };
        assert_eq!(graph.places[place].owners, [owner]);
        let other_slot = graph.fresh();
        assert_ne!(graph.reference(other_slot, history), original);
        assert_ne!(graph.reference(slot, Vec::new()), original);
    }

    const TYPES: &str = r#"
pub type View { pub text: String }
pub type Item { pub extra: String, pub text: String }
impl Item { func deinit() -> () { println(self.text) } }
func make() -> Item { Item { extra: "retained", text: "original" } }
"#;

    #[test]
    fn destructors_reject_partial_moves_across_exact_storage_paths() {
        for body in [
            "func extract(item: View) -> String [consume item] { move item.text }\nfunc main() -> String { extract(make()) }",
            "func extract(item: View) -> String [consume item] { item.text }\nfunc main() -> String { extract(make()) }",
            "func main() -> String { let item = make()\nmove item.text }",
            "func main() -> String { let { text } = make()\nmove text }",
            "func forward(item: View) -> View [consume item] { move item }\nfunc main() -> String { let item = forward(make())\nmove item.text }",
            "type Holder<T> { item: T }\nfunc main() -> String { let holder = Holder { item: make() }\nmove holder.item.text }",
            "func source() -> func() -> View { make }\nfunc main() -> String { let item = source()()\nmove item.text }",
            "enum Box<T> = Some(T)\nfunc main() -> String { let box = Box.Some(make())\nbranch box { Box.Some(item) -> move item.text } }",
            "func main() -> String { let item = make()\nlet extract = [move item] () -> move item.text\nextract() }",
            "func main() -> String { let items = [make()]\nlet item = move items[0]\nmove item.text }",
            "import core.list\nfunc main() -> String { let items = []\nitems.push(make())\nlet item = items[0]\nmove item.text }",
            "import core.list\nfunc main() -> String { let items = [].append(make())\nlet item = items[0]\nmove item.text }",
            "func main() -> String { let items = [View { text: \"plain\" }, make()]\nlet item = move items[1]\nmove item.text }",
            "func choose(flag: &Bool) -> View { branch { flag -> make()\n_ -> View { text: \"plain\" } } }\nfunc main() -> String { let item = choose(true)\nmove item.text }",
        ] {
            let body = body
                .replace("View { text:", "Item { extra: \"plain\", text:")
                .replace("View", "Item");
            let body = body.as_str();
            let (imports, body) = body
                .strip_prefix("import core.list\n")
                .map_or(("", body), |body| ("import core.list\n", body));
            let source = format!("{imports}{TYPES}\n{body}");
            let error = match crate::compile(&source) {
                Err(error) => error,
                Ok(_) => panic!("invalid partial move was accepted: {source}"),
            };
            assert!(
                error.message.contains("cannot move a field"),
                "{source}\n{error:#?}"
            );
        }
    }

    #[test]
    fn unrelated_destructors_do_not_forbid_partial_moves_from_plain_items() {
        let source = format!(
            r#"{TYPES}
func inspect(item: Item) -> () [consume item] {{ assert(item.text == "original") }}
func plain() -> View {{ View {{ text: "original" }} }}
func extract(item: View) -> String [consume item] {{ move item.text }}
func main() -> Int {{
    inspect(make())
    let text = extract(plain())
    assert(text == "original")
    42
}}
"#
        );
        let compilation = crate::compile(&source).unwrap();
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn forwarding_calls_do_not_mix_unrelated_cleanup_obligations() {
        let source = format!(
            r#"{TYPES}
func forward<T>(item: T) -> T [consume item] {{ move item }}
type Holder<T> {{ item: T }}
func wrap<T>(item: T) -> Holder<T> [consume item] {{ Holder {{ item: move item }} }}
func inspect(item: Item) -> () [consume item] {{ assert(item.text == "original") }}
func plain() -> View {{ View {{ text: "original" }} }}
func extract(item: View) -> String [consume item] {{ move item.text }}
func main() -> Int {{
    inspect(forward(make()))
    let wrapped = wrap(forward(make()))
    inspect(move wrapped.item)
    let plain_wrapped = wrap(forward(plain()))
    let text = extract(move plain_wrapped.item)
    assert(text == "original")
    42
}}
"#
        );
        crate::compile(&source).unwrap();
    }

    fn library(source: &str) -> std::sync::Arc<crate::library::Library> {
        let mut package =
            crate::package::Package::from_program_with_core("main", crate::parse(source).unwrap())
                .unwrap();
        package
            .symbol_modules
            .insert("main".into(), ("cleanup-test".into(), "main".into()));
        let compilation = crate::compiler::check(package).unwrap();
        let library = crate::library::build(&compilation).unwrap();
        std::sync::Arc::new(
            crate::library::decode(&crate::library::encode(&library).unwrap()).unwrap(),
        )
    }

    fn client(
        source: &str,
        library: std::sync::Arc<crate::library::Library>,
    ) -> Result<crate::compiler::Compilation, crate::error::FosterError> {
        let mut package =
            crate::package::Package::from_program_with_core("main", crate::parse(source).unwrap())
                .unwrap();
        crate::library::mount(&mut package, "dep", library).unwrap();
        package.modules.get_mut("main").unwrap().program =
            Some(crate::parse(&format!("import dep\n{source}")).unwrap());
        crate::compiler::check(package)
    }

    #[test]
    fn compiled_helpers_require_exact_storage_before_partial_moves() {
        let library = library(
            "pub type View { pub text: String }\npub func extract(item: View) -> String [consume item] { move item.text }",
        );
        let source = "pub type Item { pub text: String, pub extra: Int }\nimpl Item { func deinit() -> () { println(self.text) } }\nfunc main() -> String { dep::extract(Item { text: \"original\", extra: 42 }) }";
        let error = client(source, library.clone()).unwrap_err();
        assert!(
            error.message.contains("requires its own identity"),
            "{error:#?}"
        );
        assert_eq!(error.source_module.as_deref(), Some("main"), "{error:#?}");
        let source = "type Plain = dep::View\nfunc main() -> Int { let text = dep::extract(dep::View { text: \"plain\" })\nassert(text == \"plain\")\n42 }";
        let compilation = client(source, library).unwrap();
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn compiled_results_keep_private_original_destructor_obligations() {
        let library = library(
            "pub type View { pub text: String }\nimpl View { func deinit() -> () { println(self.text) } }\npub func make() -> View { View { text: \"original\" } }",
        );
        let error = client(
            "func main() -> String { let item = dep::make()\nmove item.text }",
            library,
        )
        .unwrap_err();
        assert!(error.message.contains("cannot move a field"), "{error:#?}");
    }

    #[test]
    fn compiled_contract_parameters_keep_cleanup_until_their_scope_ends() {
        let library = library(
            "pub interface View {}\npub func fail(item: View) -> () [consume item] { assert(false, \"body failure\") }",
        );
        let source = "pub type Item implements dep::View { pub text: String }\nimpl Item { func deinit() -> () { assert(false, \"cleanup failure\") } }\nfunc main() -> Int { dep::fail(Item { text: \"original\" })\n42 }";
        let compilation = client(source, library).unwrap();
        for optimize in [false, true] {
            let error =
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap_err();
            assert!(error.message.contains("body failure"), "{error:#?}");
        }
    }

    #[test]
    fn field_reborrows_keep_the_ancestor_destructors_complete_item() {
        let source = "pub type Child { pub text: String }\npub type Owner { pub child: Child }\nimpl Owner { func deinit() -> () { println(self.child.text) } }\nfunc child(owner: &Owner) -> &[owner] Child { & owner.child }\nfunc main() -> Int { let owner = Owner { child: Child { text: \"original\" } }\nlet item = child(owner)\nlet text = move item.text\nassert(text == \"original\")\n42 }";
        let error = crate::compile(source).unwrap_err();
        assert!(error.message.contains("cannot move a field"), "{error:#?}");
    }

    #[test]
    fn recovery_explains_hidden_cleanup_without_executing_a_recovered_body() {
        let source =
            format!("{TYPES}\nfunc main() -> String {{ let item = make()\nmove item.text }}");
        let package =
            crate::package::Package::from_program_with_core("main", crate::parse(&source).unwrap())
                .unwrap();
        let recovered = crate::compiler::check_recovering(package).unwrap();
        assert!(
            recovered
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("cannot move a field")),
            "{:#?}",
            recovered.diagnostics
        );
    }
}
