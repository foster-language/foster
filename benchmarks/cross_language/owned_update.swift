struct Item {var value:Int64; var text:String}
func advance(_ item:Item)->Item {var next=item; next.value=(next.value*48271)%2147483647; return next}
func run() -> Int64 {
let seed:Int64=41+Int64(CommandLine.arguments.count-1)
var item=Item(value:seed,text:"owned")
var total:Int64=0
for _ in 0..<20000000 { item=advance(item); total+=item.value }
return total
}
print(run())
