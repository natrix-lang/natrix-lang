"""Checks that compiled programs are faster than CPython and RustPython:

    python tests/performance.py

CPython is the one that runs this script; RustPython is downloaded. All three run
`tests/speed/features.py`, which has a function for each feature, and the programs in
`benchmarks`. This fails if natrix is not the fastest in one of them, or if the results
differ. Close the programs that keep your computer busy, as they make all times longer.
"""
import concurrent.futures
import hashlib
import os
import pathlib
import platform
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.request
import zipfile

root = pathlib.Path(__file__).resolve().parent.parent
target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", root / "target")).resolve()
FEATURES = root / "tests" / "speed" / "features.py"
PROGRAMS = sorted(path for path in (root / "benchmarks").glob("*.py") if path.name != "run.py")
# Natrix and the others run in turns. Each turn gives a ratio of two times that were
# measured right after each other, and the middle one of all turns counts. So it does not
# matter if the computer is slower for a while, or if a single run is disturbed.
TURNS = {"features": 11}  # The benchmarks are far from close, and take longer.
FEW_TURNS = 3
# RustPython takes long. Only where it is close, it gets more than one turn.
CLOSE, TURNS_IF_CLOSE = 0.7, 5
# RustPython has fast libraries for big integers and for hashes, and neither is clearly
# ahead. Here, natrix may take a little longer, by this factor.
ABOUT_EQUAL = {
    ("big_integer_powers", "RustPython"): 1.5,
    ("big_integer_to_text", "RustPython"): 1.5,
    ("blake2_hash", "RustPython"): 1.5,
    ("shake_hash", "RustPython"): 1.5,
}

# The version that the demo page has, too.
RELEASE = "https://github.com/RustPython/RustPython/releases/download/2026-12-28-main-114/"
LIBRARY = "rustpython-lib.zip", "993b07dc94ed0446b904478f01d94fd2d0ae3f1413c63e88af431e4eda0f616a"
RUSTPYTHON = {
    ("Linux", "x86_64"): ("rustpython-release-Linux-x86_64-unknown-linux-gnu", "c30687fbc581db077f1d415445d73093eda196c1ff3403996fa600be280cafed"),
    ("Darwin", "arm64"): ("rustpython-release-macOS-aarch64-apple-darwin", "40fdc266ca43175e88c7eb700ca671a3f1cc876d9596a2a1412914f0a2334c9e"),
    ("Windows", "AMD64"): ("rustpython-release-Windows-x86_64-pc-windows-msvc.exe", "00f02c10888abe9e04a39f81901dda66971f02ba144ceafedb398414fdb7b674"),
}


def download(name, expected, folder):
    path = folder / name
    if not path.exists() or hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        with urllib.request.urlopen(RELEASE + name, timeout=300) as answer:
            data = answer.read()
        if hashlib.sha256(data).hexdigest() != expected:
            sys.exit(f"the download of {name} is not the expected file")
        path.write_bytes(data)
    return path


def rustpython(library):
    """The path of RustPython. Unpacks its library into a folder."""
    system = platform.system(), platform.machine()
    if system not in RUSTPYTHON:
        sys.exit(f"RustPython has no download for {' '.join(system)}")
    folder = target / "rustpython" / LIBRARY[1][:12]
    folder.mkdir(parents=True, exist_ok=True)
    program = download(*RUSTPYTHON[system], folder)
    program.chmod(0o755)
    # Not kept in `target`: the cache of CI tidies that up, and would leave a part of it.
    with zipfile.ZipFile(download(*LIBRARY, folder)) as archive:
        archive.extractall(library, [name for name in archive.namelist() if "/test/" not in name])
    return program


def run(command, folder, environment):
    begin = time.perf_counter()
    result = subprocess.run([str(part) for part in command], cwd=folder, env=environment, capture_output=True, timeout=600)
    took = (time.perf_counter() - begin) * 1000
    if result.returncode:
        sys.exit(f"{command[0]} failed with {command[-1]}:\n{result.stderr.decode('utf-8', 'replace')[-2000:]}")
    return result.stdout.decode("utf-8").replace("\r\n", "\n"), took


def main():
    subprocess.run(["cargo", "build", "--release", "--locked"], cwd=root, check=True)
    compiler = target / "release" / ("natrix.exe" if os.name == "nt" else "natrix")
    plain = {**os.environ, "PYTHONUTF8": "1"}
    with tempfile.TemporaryDirectory() as folder, tempfile.TemporaryDirectory() as unpacked:
        interpreter, library = rustpython(unpacked), pathlib.Path(unpacked, "Lib")

        def build(path):
            executable = pathlib.Path(folder, path.stem + ".exe")
            subprocess.run([compiler, "build", path, "-o", executable], check=True)
            return executable

        paths = [FEATURES, *PROGRAMS]
        first = build(paths[0])  # Compiles the runtime, which the others use too.
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            executables = dict(zip(paths, [first, *pool.map(build, paths[1:])]))
        python = f"CPython {platform.python_version()}"
        commands = {
            "natrix": (lambda path: [executables[path]], plain),
            "CPython": (lambda path: [sys.executable, path], plain),
            "RustPython": (lambda path: [interpreter, path], {**plain, "RUSTPYTHONPATH": str(library)}),
        }
        results = {}

        def measure(path, name):
            """The times by feature."""
            command, environment = commands[name]
            output, took = run(command(path), folder, environment)
            times = {path.stem: took}
            found = {path.stem: output}
            if path == FEATURES:
                lines = [line.split() for line in output.splitlines()]
                times = {feature: float(time) for feature, _, time in lines}
                found = {feature: result for feature, result, _ in lines}
            results.update({(feature, name): result for feature, result in found.items()})
            return times

        def compare(path, other, turns):
            """The best times of both, and the ratios of all turns, by feature."""
            best, ratios = {}, {}
            for _ in range(turns):
                ours, theirs = measure(path, "natrix"), measure(path, other)
                if ours.keys() != theirs.keys():
                    sys.exit(f"{path.name} does not measure the same with {other}")
                for feature in ours:
                    pair = ours[feature], theirs[feature]
                    best[feature] = tuple(map(min, pair, best.get(feature, pair)))
                    ratios.setdefault(feature, []).append(pair[0] / pair[1])
            return best, {feature: statistics.median(found) for feature, found in ratios.items()}

        print(f"\n{'Milliseconds':26}{'natrix':>10}{python:>16}{'RustPython':>12}{'ratios':>13}")
        problems, measured = [], 0
        for path in paths:
            best, ratios = compare(path, "CPython", TURNS.get(path.stem, FEW_TURNS))
            slow_best, slow_ratios = compare(path, "RustPython", 1)
            if max(slow_ratios.values()) > CLOSE:
                slow_best, slow_ratios = compare(path, "RustPython", TURNS_IF_CLOSE)
            for feature, (ours, theirs) in best.items():
                measured += 1
                print(f"{feature:26}{ours:10.3f}{theirs:16.3f}{slow_best[feature][1]:12.3f}"
                      f"{ratios[feature]:7.2f}{slow_ratios[feature]:6.2f}", flush=True)
                for name, ratio in (("CPython", ratios[feature]), ("RustPython", slow_ratios[feature])):
                    if results[feature, name] != results[feature, "natrix"]:
                        problems.append(f"{feature}: {name} has another result")
                    if ratio >= ABOUT_EQUAL.get((feature, name), 1):
                        problems.append(f"{feature}: {ratio:.2f} times as long as {name}")
    if problems:
        sys.exit("\nnatrix is not the fastest, or wrong:\n  " + "\n  ".join(problems))
    print(f"\nnatrix is faster than {python} in all {measured}, and than RustPython in {measured - len(ABOUT_EQUAL)}")
    print("About equal to RustPython: " + ", ".join(feature for feature, _ in ABOUT_EQUAL))


main()
