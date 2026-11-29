func run() -> Int64 {
let seed:Int64=41+Int64(CommandLine.arguments.count-1)
var state=seed
var total:Int64=0
for _ in 0..<20000000 { state=(state*48271)%2147483647; total+=state }
return total
}
print(run())
