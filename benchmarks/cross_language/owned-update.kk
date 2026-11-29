import std/num/int64
import std/os/env
struct item { value: int64; text: string }
fun advance(it:item):item { Item(((it.value*48271.i64) % 2147483647.i64),it.text) }
fun loop(index:int64, it:item, total:int64):div int64 {
  if index >= 20000000.i64 then total
  else {
    val next = advance(it)
    loop(index+1.i64,next,total+next.value)
  }
}
pub fun main() {
  val seed = 41.i64+get-args().length.int64
  println(loop(0.i64,Item(seed,"owned"),0.i64).show)
}
