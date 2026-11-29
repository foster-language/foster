import std/num/int64
import std/os/env
struct item { value: int64; text: string }
fun observe(^it:item, flag:bool):int64 { if flag then it.value+1.i64 else it.value }
fun loop(index:int64, state:int64, total:int64, it:item):div int64 {
  if index >= 20000000.i64 then total
  else {
    val next = ((state*48271.i64) % 2147483647.i64)
    val value = observe(it,(next % 2.i64)==0.i64)
    loop(index+1.i64,next,total+value,it)
  }
}
pub fun main() {
  val seed = 41.i64+get-args().length.int64
  println(loop(0.i64,seed,0.i64,Item(seed,"owned")).show)
}
