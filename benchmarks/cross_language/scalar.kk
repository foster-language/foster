import std/num/int64
import std/os/env
fun loop(index:int64, state:int64, total:int64):div int64 {
  if index >= 20000000.i64 then total
  else {
    val next = ((state*48271.i64) % 2147483647.i64)
    loop(index+1.i64,next,total+next)
  }
}
pub fun main() { println(loop(0.i64,41.i64+get-args().length.int64,0.i64).show) }
