import std/num/int64
import std/os/env
pub fun main() {
  val seed = 41.i64 + get-args().length.int64
  var state := seed
  var values := vector-init(64,fn(i){i.int64})
  var index := 0.i64
  var total := 0.i64
  while(fn(){index < 20000000.i64}, fn(){
    val slot = (state % 64.i64).int
    val before = values[slot]
    values[slot] := ((before+state) % 2147483647.i64)
    state := ((state*48271.i64) % 2147483647.i64)
    total := total + before
    index := index + 1.i64
  })
  println(total.show)
}
