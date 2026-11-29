func run() -> Int64 {
let seed:Int64=41+Int64(CommandLine.arguments.count-1)
var state=seed
var values=(0..<64).map { Int64($0) }
var total:Int64=0
for _ in 0..<20000000 { let slot=Int(state%64); let before=values[slot]; values[slot]=(before+state)%2147483647; state=(state*48271)%2147483647; total+=before }
return total
}
print(run())
