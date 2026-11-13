"""Create an isolated instrumented copy; never edit the live game or bindings."""
from pathlib import Path
import os
import shutil

root = Path(__file__).resolve().parents[3]
game = root.parent / "foster-doom"
base = root / "target/research/doom-hotspots-2026-11-12"
consumer = base / "consumer"
(consumer / "src").mkdir(parents=True, exist_ok=True)
for source in (game / "src").glob("*.fos"):
    shutil.copy2(source, consumer / "src" / source.name)
dependency = os.path.relpath(root.parent / "foster-raylib", consumer).replace("\\", "/")
(consumer / "foster.toml").write_text(
    f'[package]\nname = "foster_doom"\nsource = "src"\n[dependencies]\nraylib = {{ path = "{dependency}" }}\n', encoding="utf-8"
)
source = (consumer / "src/main.fos").read_text(encoding="utf-8")

def replace(old, new):
    global source
    assert source.count(old) == 1, old
    source = source.replace(old, new)

replace("import core.copy.Copy", "import core.copy.Copy\nimport std.time.ContinuousClock")
replace("func game(args: &Arguments) -> Result<Int, CError> {",
        "func game(args: &Arguments) -> Result<Int, CError> {\n    let profile_clock = ContinuousClock.new()\n    let profile_start = profile_clock.now().ticks()")
replace("    let prepared = renderer::prepare(g.map)",
        '    let prepare_start = profile_clock.now().ticks()\n    let prepared = renderer::prepare(g.map)\n    println("PROFILE_PREPARE_NS:" + (profile_clock.now().ticks() - prepare_start).as_string())')
replace("        let frames = 0",
        '        println("PROFILE_STARTUP_NS:" + (profile_clock.now().ticks() - profile_start).as_string())\n        println("PROFILE_PHASE:warmup")\n        let update_ns = 0\n        let render_ns = 0\n        let draw_ns = 0\n        let frame_ns = 0\n        let active_frames = 0\n        let frames = 0')
replace("        while !closed {\n            closed = try raylib::windowShouldClose()",
        "        while !closed {\n            let frame_start = profile_clock.now().ticks()\n            closed = try raylib::windowShouldClose()")
replace("            if key_pressed(82) g = new_game_layout(g.layout)",
        '            if benchmark && frames == 60 println("PROFILE_PHASE:frames")\n            if !g.over active_frames = active_frames + 1\n            if key_pressed(82) g = new_game_layout(g.layout)')
replace("            if !g.over {\n                if !audio_test",
        "            let update_start = profile_clock.now().ticks()\n            if !g.over {\n                if !audio_test")
replace("            :frame {",
        "            update_ns = update_ns + profile_clock.now().ticks() - update_start\n            let render_start = profile_clock.now().ticks()\n            :frame {")
replace('            if audio_test && frames == 11 try raylib::takeScreenshot("target/doom/enemy-hit.png")',
        '            render_ns = render_ns + profile_clock.now().ticks() - render_start\n            if audio_test && frames == 11 try raylib::takeScreenshot("target/doom/enemy-hit.png")')
replace("                try render(g, scene)",
        "                let draw_start = profile_clock.now().ticks()\n                try render(g, scene)\n                draw_ns = draw_ns + profile_clock.now().ticks() - draw_start")
replace('                    try raylib::takeScreenshot("smoke.png")',
        '                    if smoke try raylib::takeScreenshot("smoke.png")')
replace("benchmark && n == 120 ->", "benchmark && n == 1200 ->")
replace("            frames = n\n        }",
        '            frame_ns = frame_ns + profile_clock.now().ticks() - frame_start\n            frames = n\n        }\n        println("PROFILE_PHASE:shutdown")\n        println("PROFILE_FRAMES:" + frames.as_string())\n        println("PROFILE_ACTIVE:" + active_frames.as_string())\n        println("PROFILE_UPDATE_NS:" + update_ns.as_string())\n        println("PROFILE_RENDER_NS:" + render_ns.as_string())\n        println("PROFILE_DRAW_NS:" + draw_ns.as_string())\n        println("PROFILE_FRAME_NS:" + frame_ns.as_string())\n        println("PROFILE_HP:" + g.player.hp.as_string())')
(consumer / "src/main.fos").write_bytes(source.replace("\r\n", "\n").encode("utf-8"))
for library in (root.parent / "foster-raylib/target/raylib-demo").glob("*.dll"):
    shutil.copy2(library, base / library.name)
shutil.copytree(game / "assets", base / "assets", dirs_exist_ok=True)
