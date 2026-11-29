import std/num/int64
import std/os/env
pub fun main() {
  val seed = 41.i64 + get-args().length.int64
  var values := vector-init(64,fn(i){i.int64})
  fun loop(index:int64, state:int64, total:int64) {
    if index >= 20000000.i64 then total
    else {
      val slot = (state % 64.i64).int
      val before = values[slot]
      values[slot] := ((before+state) % 2147483647.i64)
      val next = (state*48271.i64) % 2147483647.i64
      loop(index+1.i64,next,total+before)
    }
  }
  println(loop(0.i64,seed,0.i64).show)
}
