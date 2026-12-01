"""Measure elapsed time from CLI spawn to the armed JSON response with a warm viewer."""

from __future__ import annotations

import argparse
from pathlib import Path
from statistics import median
import subprocess
import tempfile
from time import perf_counter

from cli_parity import BASE_PLAN, PYTHON, Fixture, encode, event, read_line


def prepare_transcript(fixture: Fixture, source: Path | None) -> None:
    if source:
        captured = source.read_bytes()
        end = captured.rfind(b"\n")
        fixture.transcript.write_bytes(captured[:end + 1])
    else:
        line = encode({
            "type": "response_item",
            "timestamp": "fixture-time",
            "payload": {
                "type": "function_call_output",
                "item": {"content": "가나다 WorkFlow sample output " * 24},
            },
        })
        count = 39_000_000 // len(line)
        with fixture.transcript.open("wb") as output:
            block = line * 1000
            for _ in range(count // 1000):
                output.write(block)
            output.write(line * (count % 1000))
    fixture.append(event("task_started"))


def timed_arm(fixture: Fixture) -> float:
    start = perf_counter()
    with fixture.watch(BASE_PLAN) as watcher:
        assert watcher.stdout is not None
        prepared = read_line(watcher.stdout)
        assert prepared["path"] == str(fixture.directory / "workflow.html")
        return (perf_counter() - start) * 1000


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--transcript", type=Path)
    parser.add_argument("--samples", type=int, default=9)
    options = parser.parse_args()
    assert options.samples > 0
    binary = str(options.binary.resolve())
    with tempfile.TemporaryDirectory() as directory:
        fixture = Fixture(Path(directory), PYTHON)
        prepare_transcript(fixture, options.transcript)
        fixture.directory.mkdir(parents=True)
        html = fixture.directory / "workflow.html"
        html.write_text("<main>Ready</main>")
        with subprocess.Popen([binary, "--serve", str(html)], stdout=subprocess.PIPE, bufsize=0) as viewer:
            assert viewer.stdout is not None
            try:
                fixture.viewer_path.write_bytes(encode(read_line(viewer.stdout)))
                commands = {"Python": PYTHON, "Rust": (binary,)}
                samples: dict[str, list[float]] = {name: [] for name in commands}
                for run in range(options.samples + 2):
                    order = commands if run % 2 == 0 else reversed(commands)
                    for name in order:
                        fixture.command = commands[name]
                        elapsed = timed_arm(fixture)
                        if run >= 2:
                            samples[name].append(elapsed)
                print(f"{fixture.transcript.stat().st_size:,} transcript bytes, {options.samples} runs each")
                for name, timings in samples.items():
                    print(f"{name}: median {median(timings):.1f} ms, range {min(timings):.1f}–{max(timings):.1f} ms")
            finally:
                viewer.terminate()


if __name__ == "__main__":
    main()
