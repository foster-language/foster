//! One permission relation for boundary verification and diagnostic explanations.
//! Storage provenance is supplied by call binding/loan analysis, never inferred
//! from an effect's spelling here. Suspension is checked separately.
use crate::ast::{Effect, EffectKind as K};

pub fn kind_name(kind: K) -> &'static str {
    match kind {
        K::Read => "read",
        K::Mut => "mut",
        K::Reshape => "reshape",
        K::Consume => "consume",
    }
}

fn kind_covers(required: K, granted: K, same_path: bool) -> bool {
    match required {
        K::Read => true,
        K::Mut => matches!(granted, K::Mut | K::Reshape),
        K::Reshape => granted == K::Reshape,
        // Existing descendant extraction: mut/reshape may extract a child,
        // but cannot consume the owner designated by that permission itself.
        K::Consume => {
            granted == K::Consume || (!same_path && matches!(granted, K::Mut | K::Reshape))
        }
    }
}

#[derive(Debug)]
pub struct PermissionExplanation<'a> {
    pub required: &'a Effect,
    /// A covering grant, or the closest ancestor grant that was insufficient.
    pub grant: Option<&'a Effect>,
    pub through_captures: bool,
    granted: bool,
}

impl<'a> PermissionExplanation<'a> {
    pub fn check(required: &'a Effect, grants: &'a [Effect]) -> Self {
        let grant = grants.iter().find(|grant| {
            grant.target.covers(&required.target)
                && kind_covers(required.kind, grant.kind, grant.target == required.target)
        });
        let granted = grant.is_some();
        let grant = grant.or_else(|| {
            grants
                .iter()
                .filter(|g| g.target.covers(&required.target))
                // Prefer an explicit mutation bound over an implicit read of
                // the same path. This is diagnostic selection, not a new
                // ordering that treats consume as mutation authority.
                .max_by_key(|g| {
                    (
                        g.target.children.len(),
                        match g.kind {
                            K::Read | K::Consume => 0,
                            K::Mut => 1,
                            K::Reshape => 2,
                        },
                    )
                })
        });
        Self {
            required,
            grant,
            through_captures: false,
            granted,
        }
    }

    pub fn callable(
        required: &'a Effect,
        grants: &'a [Effect],
        explicit_groups: impl Iterator<Item = &'a str>,
    ) -> Self {
        let direct = Self::check(required, grants);
        if direct.granted
            || !required.capture
            || required.kind == K::Consume
            || explicit_groups
                .into_iter()
                .any(|g| g == required.target.root)
        {
            return direct;
        }
        let grant = grants.iter().find(|g| {
            g.target.root == "$captures"
                && g.target.children.is_empty()
                && kind_covers(required.kind, g.kind, true)
        });
        if let Some(grant) = grant {
            return Self {
                required,
                grant: Some(grant),
                through_captures: true,
                granted: true,
            };
        }
        let grant = direct.grant.or_else(|| {
            grants
                .iter()
                .find(|g| g.target.root == "$captures" && g.target.children.is_empty())
        });
        Self { grant, ..direct }
    }

    pub fn is_granted(&self) -> bool {
        self.granted
    }

    pub fn note(&self, subject: &str, contract: &str) -> String {
        let required = format!(
            "{subject} requires `{}` access to `{}`",
            kind_name(self.required.kind),
            self.required.target
        );
        match self.grant {
            Some(grant) if self.granted => format!(
                "{required}; {contract} grants `{}` access to `{}`, covering this requirement{}.",
                kind_name(grant.kind),
                grant.target,
                if self.through_captures {
                    " through borrowed captures"
                } else {
                    ""
                }
            ),
            Some(grant) => format!(
                "{required}; {contract} grants `{}` access to `{}`. That grant does not cover the required operation.",
                kind_name(grant.kind),
                grant.target
            ),
            None => format!("{required}; {contract} grants no covering permission for that path."),
        }
    }
}

pub fn effects_are_subset(required: &[Effect], grants: &[Effect]) -> bool {
    required
        .iter()
        .all(|effect| PermissionExplanation::check(effect, grants).is_granted())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::GroupPath;

    fn effect(kind: K, root: &str, children: &[&str]) -> Effect {
        Effect {
            kind,
            capture: false,
            target: GroupPath::root(root)
                .with_children(&children.iter().map(|s| s.to_string()).collect::<Vec<_>>()),
        }
    }

    #[test]
    fn permissions_cover_descendants_without_consuming_the_owner() {
        for kind in [K::Read, K::Mut, K::Reshape, K::Consume] {
            let grant = [effect(kind, "owner", &[])];
            assert!(effects_are_subset(
                &[effect(K::Read, "owner", &["field"])],
                &grant
            ));
            assert_eq!(
                effects_are_subset(&[effect(K::Mut, "owner", &[])], &grant),
                matches!(kind, K::Mut | K::Reshape)
            );
            assert_eq!(
                effects_are_subset(&[effect(K::Reshape, "owner", &[])], &grant),
                kind == K::Reshape
            );
            assert_eq!(
                effects_are_subset(&[effect(K::Consume, "owner", &[])], &grant),
                kind == K::Consume
            );
            assert_eq!(
                effects_are_subset(&[effect(K::Consume, "owner", &["field"])], &grant),
                kind != K::Read
            );
            assert!(!effects_are_subset(
                &[effect(K::Read, "another", &[])],
                &grant
            ));
        }
        let grant = [effect(K::Reshape, "owner", &["field"])];
        assert!(!effects_are_subset(&[effect(K::Mut, "owner", &[])], &grant));
        assert!(!effects_are_subset(
            &[effect(K::Mut, "owner", &["sibling"])],
            &grant
        ));
        assert!(!effects_are_subset(
            &[effect(K::Mut, "owner", &["$items"])],
            &grant
        ));
    }

    #[test]
    fn capture_capability_cannot_authorize_an_argument_or_consume_an_owner() {
        let mut required = effect(K::Reshape, "captured", &["field"]);
        required.capture = true;
        let grants = [effect(K::Reshape, "$captures", &[])];
        let explanation = PermissionExplanation::callable(&required, &grants, std::iter::empty());
        assert!(explanation.is_granted() && explanation.through_captures);
        assert!(
            !PermissionExplanation::callable(&required, &grants, ["captured"].into_iter())
                .is_granted()
        );
        required.kind = K::Consume;
        assert!(
            !PermissionExplanation::callable(&required, &grants, std::iter::empty()).is_granted()
        );
        required.kind = K::Reshape;
        required.capture = false;
        assert!(
            !PermissionExplanation::callable(&required, &grants, std::iter::empty()).is_granted()
        );
    }

    #[test]
    fn explanation_reports_the_closest_grant_without_promoting_it() {
        let required = effect(K::Reshape, "owner", &["field", "nested"]);
        let grants = [
            effect(K::Read, "owner", &[]),
            effect(K::Mut, "owner", &["field"]),
        ];
        let explanation = PermissionExplanation::check(&required, &grants);
        assert!(!explanation.is_granted());
        assert_eq!(explanation.grant, Some(&grants[1]));
        assert!(
            explanation
                .note("This call", "the contract")
                .contains("grants `mut` access to `owner.field`")
        );
    }
}
