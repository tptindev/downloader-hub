#!/usr/bin/env python3
"""Repeatable yt-dlp benchmark. Standard library only; media is always temporary.

Example (PowerShell): python tools/bench_download.py --ytdlp <exe> --aria2c <exe>
  --ffmpeg-location <bin> --deno <exe> --scratch <directory>
Logs, JSON measurements and report.txt remain in scratch; each media directory
is removed even after timeout. Average speed includes extraction and merging.
"""

import argparse
import datetime
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile
import time


PROGRESS = "download:P|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.speed)s|%(progress.eta)s"
METHODS = {
    "base4": ["--concurrent-fragments", "4"],
    "chunk10M": ["--concurrent-fragments", "4", "--http-chunk-size", "10M"],
    "aria8": ["--concurrent-fragments", "4", "--downloader-args", "aria2c:-x8 -s8 -k1M"],
    "aria16": ["--concurrent-fragments", "4", "--downloader-args", "aria2c:-x16 -s16 -k1M"],
    "frag8": ["--concurrent-fragments", "8"],
    "frag16": ["--concurrent-fragments", "16"],
}


def kill_tree(proc):
    if os.name == "nt":
        subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
    else:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    proc.wait()


def run(command, log, timeout):
    start = time.monotonic()
    with log.open("w", encoding="utf-8") as output:
        proc = subprocess.Popen(command, stdout=output, stderr=subprocess.STDOUT,
                                start_new_session=os.name != "nt")
        timed_out = False
        try:
            proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            kill_tree(proc)
            timed_out = True
        except KeyboardInterrupt:
            kill_tree(proc)
            raise
    return proc.returncode, time.monotonic() - start, timed_out


def metrics(log):
    text = log.read_text(encoding="utf-8", errors="replace")
    # aria2's last console status can share a line with yt-dlp's final P marker.
    rows = [match.split("|") for match in re.findall(r"P\|([^\r\n]*)", text)]
    numeric = [sum(len(row) == 4 and re.fullmatch(r"\d+(?:\.\d+)?", row[i]) is not None
                   for row in rows) for i in range(4)]
    return {"progress_lines": len(rows),
            "standalone_progress_lines": sum(line.startswith("P|") for line in text.splitlines()),
            "backend": ("hlsnative" if "[hlsnative]" in text else
                        "dashsegments" if "[dashsegments]" in text else
                        "aria2c" if re.search(r"\[#\w+ .*CN:", text) else "native/unknown"),
            "numeric_bytes_total_speed_eta": numeric,
            "http403": bool(re.search(r"\b403\b|Forbidden", text, re.I)),
            "throttle_warning": bool(re.search(r"throttl|Too Many Requests|\b429\b", text, re.I)),
            "errors": [line for line in text.splitlines() if "ERROR" in line][-3:]}


def snapshot(folder):
    return {str(p.relative_to(folder)): p.stat().st_size for p in folder.rglob("*") if p.is_file()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ytdlp", required=True, type=Path)
    parser.add_argument("--aria2c", required=True, type=Path)
    parser.add_argument("--ffmpeg-location", required=True, type=Path)
    parser.add_argument("--deno", required=True, type=Path)
    parser.add_argument("--scratch", required=True, type=Path)
    parser.add_argument("--repeats", type=int, default=2)
    parser.add_argument("--timeout", type=float, default=300)
    parser.add_argument("--cancel-after", type=float, default=8)
    parser.add_argument("--resume-only", action="store_true",
                        help="Repeat cancellation probe, preserving earlier matrix results")
    parser.add_argument("--only-source", choices=("youtube1080", "direct", "hls"),
                        help="Measure a single source (use a separate scratch directory)")
    parser.add_argument("--only-method", choices=tuple(METHODS),
                        help="Measure a single method (use a separate scratch directory)")
    parser.add_argument("--resume-format", help="Optional yt-dlp format for the cancellation probe")
    parser.add_argument("--resume-save-interval", type=int,
                        help="Override aria2 auto-save interval for the probe; default leaves aria2 unchanged")
    parser.add_argument("--skip-resume", action="store_true",
                        help="Only run the selected throughput measurements")
    parser.add_argument("--youtube", default="https://www.youtube.com/watch?v=aqz-KE-bpKQ")
    parser.add_argument("--direct", default="https://download.blender.org/demo/movies/Cycles_Demoreel_2015.mov")
    parser.add_argument("--hls", default="https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8")
    args = parser.parse_args()
    for path in (args.ytdlp, args.aria2c, args.deno):
        if not path.is_file():
            parser.error(f"Missing executable: {path}")
    args.scratch.mkdir(parents=True, exist_ok=True)
    common = [str(args.ytdlp.resolve()), "--ignore-config", "--no-playlist", "--newline",
              "--progress", "--progress-template", PROGRESS, "--socket-timeout", "20",
              "--retries", "1", "--fragment-retries", "1", "--abort-on-unavailable-fragments",
              "--ffmpeg-location", str(args.ffmpeg_location.resolve()),
              "--js-runtimes", "deno:" + str(args.deno.resolve())]
    sources = [("youtube1080", args.youtube, ["-f", "bv*[height<=1080]+ba"]),
               ("direct", args.direct, []), ("hls", args.hls, [])]
    results = []
    metadata = {"date": datetime.datetime.now().astimezone().isoformat(),
                "sources": sources, "common": common, "versions": {}}
    for name, path in (("yt-dlp", args.ytdlp), ("aria2c", args.aria2c), ("deno", args.deno)):
        metadata["versions"][name] = subprocess.check_output(
            [str(path), "--version"], text=True, encoding="utf-8").splitlines()[0]
    if args.resume_only:
        saved = json.loads((args.scratch / "results.json").read_text(encoding="utf-8"))
        results = saved.pop("runs")
        metadata = saved
        for row in results:
            log = args.scratch / f'{row["source"]}-{row["method"]}-{row["repeat"]}.log'
            row.update(metrics(log))

    def command(method, folder, url, extra):
        options = METHODS[method].copy()
        if method.startswith("aria"):
            options += ["--downloader", str(args.aria2c.resolve())]
        return common + options + extra + ["-o", str(folder / "media.%(ext)s"), url]

    def save():
        (args.scratch / "results.json").write_text(json.dumps(
            {**metadata, "runs": results}, indent=2, ensure_ascii=False), encoding="utf-8")
        lines = ["yt-dlp benchmark " + metadata["date"], json.dumps(metadata["versions"]),
                 "Speed = final media bytes / total wall time (MiB/s); failed runs have no speed.",
                 "Throttle column only detects explicit warnings, not silent server rate limits.",
                 "| Source | Method | Backend | Run | Seconds | MiB | MiB/s | Exit | Timeout | 403 | Throttle | P markers | numeric bytes/total/speed/eta |",
                 "|---|---|---|---:|---:|---:|---:|---:|---|---|---|---:|---|"]
        for row in results:
            lines.append("| " + " | ".join(str(row.get(k, "-")) for k in (
                "source", "method", "backend", "repeat", "seconds", "mib", "mib_s", "exit", "timeout",
                "http403", "throttle_warning", "progress_lines", "numeric_bytes_total_speed_eta")) + " |")
        if "resume" in metadata:
            lines += ["", "Resume evidence:", json.dumps(metadata["resume"], indent=2)]
        (args.scratch / "report.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")

    for source, url, extra in ([] if args.resume_only else sources):
        if args.only_source and source != args.only_source:
            continue
        for method in METHODS:
            if args.only_method and method != args.only_method:
                continue
            for repeat in range(1, args.repeats + 1):
                label = f"{source}-{method}-{repeat}"
                log = args.scratch / (label + ".log")
                with tempfile.TemporaryDirectory(prefix="media-", dir=args.scratch) as tmp:
                    folder = Path(tmp)
                    cmd = command(method, folder, url, extra)
                    code, elapsed, timeout = run(cmd, log, args.timeout)
                    size = sum(p.stat().st_size for p in folder.glob("media.*")
                               if p.suffix not in (".part", ".ytdl", ".aria2")) if code == 0 else 0
                    row = {"source": source, "method": method, "repeat": repeat,
                           "seconds": round(elapsed, 2), "mib": round(size / 2**20, 2),
                           "mib_s": round(size / 2**20 / elapsed, 3) if code == 0 else None,
                           "exit": code, "timeout": timeout, "command": cmd, **metrics(log)}
                    results.append(row)
                save()
                print(label, code, row["seconds"], row["mib_s"], flush=True)

    if args.skip_resume:
        save()
        return

    # Rate-limit only the cancellation probe, so a fast link cannot finish first.
    with tempfile.TemporaryDirectory(prefix="resume-", dir=args.scratch) as tmp:
        folder = Path(tmp)
        debug = args.scratch / "resume-aria-debug.log"
        cmd = command("aria8", folder, args.direct,
                      ["-f", args.resume_format] if args.resume_format else [])
        index = cmd.index("--downloader-args") + 1
        cmd[index] += f' --log="{debug}" --log-level=debug'
        if args.resume_save_interval is not None:
            cmd[index] += f" --auto-save-interval={args.resume_save_interval}"
        cmd += ["--limit-rate", "2M"]
        interrupted = args.scratch / "resume-killed.log"
        first = run(cmd, interrupted, args.cancel_after)
        before = snapshot(folder)
        debug_offset = debug.stat().st_size if debug.exists() else 0
        # Only the interrupted attempt needs a cap; resume at full speed.
        cmd = cmd[:-2]
        resumed_log = args.scratch / "resume-restarted.log"
        second = run(cmd, resumed_log, args.timeout)
        text = ""
        if debug.exists():
            with debug.open("rb") as log:
                log.seek(debug_offset)
                text = log.read().decode("utf-8", errors="replace")
        metadata["resume"] = {"killed": first, "before_restart": before,
                              "url": args.direct, "restart_command": cmd,
                              "restart": second, "after_restart": snapshot(folder),
                              "restart_progress": metrics(resumed_log),
                              "range_headers": re.findall(r"Range: bytes=[^\r\n]+", text)[:100],
                              "debug_restart_offset": debug_offset,
                              "note": "Preallocated file size alone does not prove resume; inspect control file and Range requests in debug log."}
    save()
    print(args.scratch / "report.txt", flush=True)


if __name__ == "__main__":
    main()
