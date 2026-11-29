struct Item {var value:Int64; var text:String}
func observe(_ item:Item,_ flag:Bool)->Int64 {flag ? item.value+1 : item.value}
func run() -> Int64 {
let seed:Int64=41+Int64(CommandLine.arguments.count-1)
var state=seed
let item=Item(value:seed,text:"owned")
var total:Int64=0
for _ in 0..<20000000 { state=(state*48271)%2147483647; total+=observe(item,state%2==0) }
return total
}
print(run())
