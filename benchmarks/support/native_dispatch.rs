// Shared by Criterion and compiler regressions so scaling inputs stay executable.
pub fn candidates(count: usize) -> String {
    let mut source = String::from(
        "pub interface Answer { pub func answer() -> Int [read self] }\npub type Envelope<T> { pub value: T }\npub interface Provider implements Answer { pub func build() -> Envelope<Self> [read self] }\nfunc build(provider: &Provider) -> Envelope<Provider> { provider.build() }\n",
    );
    for index in 0..count {
        source.push_str(&format!(
            "pub type Item{index} implements Provider {{ pub number: Int }}\n\
             impl Item{index} {{\n\
               pub func answer() -> Int {{ self.number }}\n\
               pub func build() -> Envelope<Item{index}> {{ Envelope {{ value: Item{index} {{ number: self.number }} }} }}\n\
             }}\n\
             pub type Other{index} {{ pub number: Int }}\n\
             impl Other{index} {{ pub func unrelated{index}() -> Int {{ self.number }} }}\n"
        ));
    }
    source.push_str("func main() -> Int {\nlet total = 0\n");
    for index in 0..count {
        source.push_str(&format!(
            "let item{index} = build(Item{index} {{ number: 42 }})\n\
             total = total + item{index}.value.answer()\n\
             let other{index} = Other{index} {{ number: 0 }}\n\
             total = total + other{index}.unrelated{index}()\n"
        ));
    }
    source.push_str(&format!("assert(total == {})\n42\n}}\n", count * 42));
    source
}

pub fn views(depth: usize) -> String {
    let mut source = String::new();
    for level in 0..=depth {
        let parent = if level == 0 {
            String::new()
        } else {
            format!("implements View{} ", level - 1)
        };
        source.push_str(&format!(
            "interface View{level} {parent}{{ func number() -> Int [read self] }}\n"
        ));
    }
    source.push_str(&format!("type Item implements View{depth} {{ number: Int }}\nimpl Item {{ func number() -> Int {{ self.number }} }}\n"));
    for level in 0..depth {
        source.push_str(&format!(
            "func step{level}() -> View{level} {{ step{}() }}\n",
            level + 1
        ));
    }
    source.push_str(&format!("func step{depth}() -> View{depth} {{ Item {{ number: 42 }} }}\nfunc main() -> Int {{ step0().number() }}\n"));
    source
}
