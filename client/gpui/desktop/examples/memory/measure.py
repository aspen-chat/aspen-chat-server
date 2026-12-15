#!/usr/bin/env python3
"""Runs the `memory` example once and reads its memory at each state it announces.

    measure.py --binary PATH --results DIR --tag TAG -- <the example's arguments>

The binary is the example built with `--release --features automation,loopback-http`. At each
`MEASURE <label> ...` line it prints, this reads the process's `/proc/<pid>/smaps_rollup` (PSS,
RSS, private memory) and `/proc/<pid>/smaps` summed by mapping, and the video memory the NVIDIA
driver reports for the process, and writes them to `<results>/<tag>-<label>.json`. GPUI runs in
one process, so the process's figures are the app's. Exits with the example's exit code, or 1
when it announced nothing."""
import argparse, collections, json, os, re, subprocess, sys, time


def rollup(pid):
    fields = {}
    with open(f"/proc/{pid}/smaps_rollup") as f:
        for line in f:
            parts = line.split()
            if len(parts) == 3 and parts[2] == "kB":
                fields[parts[0].rstrip(":")] = int(parts[1])
    return fields


def kind_of(name):
    """What a mapping is, for summing: the heap, anonymous memory (malloc's arenas, thread
    stacks, and allocations mapped on their own), the driver's buffers, or a file."""
    if not name:
        return "anonymous"
    if name in ("[heap]", "[stack]", "[vdso]", "[vvar]", "[vsyscall]"):
        return name
    if name.startswith("/dev/nvidia") or name.startswith("/dev/dri"):
        return "gpu: " + name
    if name.startswith("/memfd:") or name.startswith("/dev/shm") or name.startswith("/SYSV"):
        return "shared: " + re.sub(r"\s*\(deleted\)$", "", name)
    if ".so" in name:
        return "library: " + name.rsplit("/", 1)[-1].split(".so")[0]
    if name.endswith((".ttf", ".otf", ".ttc", ".woff2")):
        return "font: " + name.rsplit("/", 1)[-1]
    return "file: " + name.rsplit("/", 1)[-1]


def by_mapping(pid):
    """PSS and private dirty memory by kind of mapping, in kB."""
    pss, dirty = collections.Counter(), collections.Counter()
    kind = "?"
    with open(f"/proc/{pid}/smaps") as f:
        for line in f:
            header = re.match(r"^[0-9a-f]+-[0-9a-f]+ \S+ \S+ \S+ \S+\s*(.*)$", line)
            if header:
                kind = kind_of(header.group(1).strip())
            elif line.startswith("Pss:"):
                pss[kind] += int(line.split()[1])
            elif line.startswith("Private_Dirty:"):
                dirty[kind] += int(line.split()[1])
    return {k: {"pss": v, "private_dirty": dirty[k]} for k, v in pss.most_common()}


def video_memory(pid):
    """The video memory the NVIDIA driver lists for `pid`, in MiB; None without the driver's
    tool or when it lists none."""
    try:
        table = subprocess.run(["nvidia-smi"], capture_output=True, text=True, timeout=20).stdout
    except (OSError, subprocess.TimeoutExpired):
        return None
    for line in table.splitlines():
        cells = line.strip("| ").split()
        if len(cells) >= 6 and cells[3] == str(pid) and cells[-1].endswith("MiB"):
            return int(cells[-1][:-3])
    return None


def main():
    arguments = argparse.ArgumentParser()
    arguments.add_argument("--binary", required=True)
    arguments.add_argument("--results", required=True)
    arguments.add_argument("--tag", required=True)
    arguments.add_argument("example", nargs=argparse.REMAINDER)
    options = arguments.parse_args()
    example = options.example[1:] if options.example[:1] == ["--"] else options.example
    os.makedirs(options.results, exist_ok=True)
    started = time.time()
    run = subprocess.Popen([options.binary, *example], stdout=subprocess.PIPE, text=True, bufsize=1)
    announced = 0
    for line in run.stdout:
        line = line.rstrip("\n")
        if not line.startswith("MEASURE "):
            print(line, flush=True)
            continue
        label, *pairs = line.split()[1:]
        state = dict(pair.split("=", 1) for pair in pairs)
        memory = rollup(run.pid)
        result = {
            "tag": options.tag,
            "label": label,
            "seconds": round(time.time() - started, 1),
            "state": state,
            "rollup_kb": memory,
            "by_mapping_kb": by_mapping(run.pid),
            "video_memory_mib": video_memory(run.pid),
        }
        with open(os.path.join(options.results, f"{options.tag}-{label}.json"), "w") as f:
            json.dump(result, f, indent=1)
        announced += 1
        heap = result["by_mapping_kb"]
        print(f"{options.tag} {label}: PSS {memory['Pss'] / 1024:.0f} MB, RSS {memory['Rss'] / 1024:.0f} MB, "
              f"heap+anonymous {(heap.get('[heap]', {}).get('pss', 0) + heap.get('anonymous', {}).get('pss', 0)) / 1024:.0f} MB, "
              f"video {result['video_memory_mib']} MiB, {' '.join(pairs)}", flush=True)
    code = run.wait()
    print(f"exit {code}", flush=True)
    sys.exit(code if code else (0 if announced else 1))


main()
