#!/usr/bin/env python3
"""Offline Linux voice measurements: python3 -I scripts/voice_bench.py ROOT CORPUS.jsonl STYLE [STT_ID]"""
from collections import Counter, defaultdict
from contextlib import contextmanager
import json
import math
import os
from pathlib import Path
import re
import resource
import signal
import stat
import subprocess
import sys
import threading
from time import perf_counter
import unicodedata


SAMPLE_MS = 25
THREADS = (1, 2, 4, 8)


def require(condition):
    if not condition:
        raise ValueError


def private_file(path):
    require(stat.S_ISREG(path.lstat().st_mode))
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW | os.O_NOCTTY)
    f = os.fdopen(fd, 'rb')
    info = os.fstat(fd)
    if not (stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
            and info.st_nlink == 1 and not info.st_mode & 0o077):
        f.close()
        raise ValueError
    return f


def words(text):
    return re.findall(r'\w+', unicodedata.normalize('NFC', text).casefold())


def contains(tokens, phrase):
    return any(tokens[i:i+len(phrase)] == phrase for i in range(len(tokens) - len(phrase) + 1))


def corpus(path):
    directory = path.parent.lstat()
    require(stat.S_ISDIR(directory.st_mode) and directory.st_uid == os.getuid()
            and not directory.st_mode & 0o077)
    with private_file(path) as manifest:
        for line in manifest:
            row = json.loads(line.decode('utf-8'))
            require(row.keys() == {'pcm', 'lang', 'text', 'terms'})
            name, lang, text = row['pcm'], row['lang'], row['text']
            require(name == Path(name).name and name not in ('', '..'))
            require(lang in ('ru', 'en', 'mixed') and len(text) <= 240 and '\0' not in text)
            reference = words(text)
            require(reference and isinstance(row['terms'], list))
            terms = [words(term) for term in row['terms']]
            require(all(term and contains(reference, term) for term in terms))
            require(len(set(map(tuple, terms))) == len(terms))
            with private_file(path.parent / name) as source:
                pcm = source.read(960001)
            require(0 < len(pcm) <= 960000 and len(pcm) % 2 == 0 and not pcm.startswith(b'RIFF'))
            request = {'lang': 'ru' if lang == 'mixed' else lang, 'text': text}
            yield pcm, lang, reference, terms, json.dumps(request, ensure_ascii=False).encode() + b'\n'


def distance(reference, hypothesis):
    previous = list(range(len(hypothesis) + 1))
    for i, expected in enumerate(reference, 1):
        row = [i]
        for j, actual in enumerate(hypothesis, 1):
            row.append(min(row[-1] + 1, previous[j] + 1, previous[j-1] + (actual != expected)))
        previous = row
    return previous[-1]


def percentiles(values):
    ordered = sorted(values)
    return {f'p{p}': ordered[math.ceil(len(ordered) * p / 100) - 1] for p in (50, 95)}


def sample_memory(pid, stop, peak):
    proc = Path('/proc') / str(pid)
    while not stop.is_set():
        try:
            status = proc.joinpath('status').read_text(errors='replace')
            for field, key in [('VmRSS', 'rss'), ('VmSwap', 'swap')]:
                match = re.search(rf'^{field}:\s+(\d+)', status, re.M)
                if match:
                    peak[key] = max(peak.get(key, 0), int(match[1]))
            if peak.get('pss', 0) is not None:
                rollup = proc.joinpath('smaps_rollup').read_text()
                match = re.search(r'^Pss:\s+(\d+)', rollup, re.M)
                if match:
                    peak['pss'] = max(peak.get('pss', 0), int(match[1]))
        except PermissionError:
            # PR_SET_DUMPABLE=0 can hide PSS after startup; discard pre-lock samples.
            peak['pss'] = None
        except OSError:
            return  # The worker may exit between the two reads.
        stop.wait(SAMPLE_MS / 1000)


@contextmanager
def worker(command):
    stop, peak = threading.Event(), {}
    start = perf_counter()
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, env={'LC_ALL': 'C.UTF-8'}) as child:
        monitor = threading.Thread(target=sample_memory, args=(child.pid, stop, peak))
        monitor.start()
        try:
            signal.alarm(120)
            yield child, start, peak
            require(child.wait() == 0)
        finally:
            signal.alarm(0)
            stop.set()
            if child.poll() is None:
                child.kill()
            monitor.join()


def child_cpu():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return (usage.ru_utime + usage.ru_stime) * 1000


def listen(command, pcm):
    before = child_cpu()
    with worker(command) as (child, start, peak):
        output, _ = child.communicate(pcm)
        wall = (perf_counter() - start) * 1000
    cpu = child_cpu() - before
    result = json.loads(output.decode('utf-8'))
    require(result.keys() == {'text', 'samples', 'stt_ms'})
    samples, ms = result['samples'], result['stt_ms']
    require(type(samples) is int and 0 < samples <= len(pcm) // 2)
    require(type(ms) is int and ms >= 0 and isinstance(result['text'], str))
    duration = samples * 1000 / 16000
    return (dict(wall_ms=wall, cpu_ms=cpu, audio_ms=duration, rtf=wall/duration, stt_ms=ms),
            peak, words(result['text']), samples * 2 < len(pcm))


def speak(command, request):
    rows = []
    previous = 0
    with worker(command) as (child, start, peak):
        for turn in range(2):
            if turn:
                start = perf_counter()
            child.stdin.write(request)
            child.stdin.flush()
            header = child.stdout.read(4)
            require(len(header) == 4)
            size = int.from_bytes(header, 'little')
            require(0 < size <= 30 * 44100 * 2 and size % 2 == 0)
            first = min(1024, size)
            require(len(child.stdout.read(first)) == first)
            ttfa = (perf_counter() - start) * 1000
            require(len(child.stdout.read(size - first)) == size - first)
            wall = (perf_counter() - start) * 1000
            fields = Path(f'/proc/{child.pid}/stat').read_bytes().rsplit(b')', 1)[1].split()
            cpu = (int(fields[11]) + int(fields[12])) * 1000 / os.sysconf('SC_CLK_TCK')
            duration = size * 1000 / (2 * 44100)
            rows.append(dict(wall_ms=wall, cpu_ms=cpu-previous, audio_ms=duration,
                             rtf=wall/duration, ttfa_ms=ttfa))
            previous = cpu
        child.stdin.close()
        require(child.stdout.read(1) == b'')
    return rows, peak


def peaks(samples):
    return {key: max(p[key] for p in samples) if all(p.get(key) is not None for p in samples)
            else None for key in ('rss', 'pss', 'swap')}


def measure(root, manifest, style, threads, listener):
    rows, memory = defaultdict(list), defaultdict(list)
    quality = defaultdict(lambda: defaultdict(Counter))
    args = [root / 'models', str(threads)]
    for pcm, lang, reference, terms, request in corpus(manifest):
        for phase in ('stt_cold', 'stt_cache_repeat'):
            metrics, peak, hypothesis, early = listen([listener, *args], pcm)
            rows[phase].append(metrics)
            memory[phase].append(peak)
            quality[phase][lang].update(n=1, words=len(reference), errors=distance(reference, hypothesis),
                                        terms=len(terms), hits=sum(contains(hypothesis, t) for t in terms),
                                        empty=int(not hypothesis), early_endpoint=int(early))
        pair, peak = speak([root / 'bin/jarvis-speak', *args, style], request)
        rows['tts_cold'].append(pair[0])
        rows['tts_warm'].append(pair[1])
        memory['tts_pair'].append(peak)
    require(rows)
    run = {'threads': threads}
    for phase, values in rows.items():
        summary = {k: percentiles(v[k] for v in values) for k in values[0]}
        run[phase] = dict(n=len(values), **summary)
        if phase in quality:
            for counts in quality[phase].values():
                counts['wer'] = counts['errors'] / counts['words']
                counts['term_accuracy'] = counts['hits'] / counts['terms'] if counts['terms'] else None
            run[phase]['quality'] = quality[phase]
    for phase, samples in memory.items():
        run.setdefault(phase, {})['peak_kib'] = peaks(samples)
    return run


def timeout(signum, frame):
    raise TimeoutError


def main():
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    signal.signal(signal.SIGALRM, timeout)
    root, manifest, style, *ids = sys.argv[1:]
    listener = Path(root) / 'bin/jarvis-listen'
    if ids:
        require(len(ids) == 1 and re.fullmatch('[a-zA-Z0-9_-]{1,64}', ids[0]))
        listener = listener.with_name('jarvis-listen-' + ids[0])
        for path, kind in ((Path(root), stat.S_ISDIR), (listener.parent, stat.S_ISDIR),
                           (listener, stat.S_ISREG)):
            info = path.lstat()
            require(kind(info.st_mode) and info.st_uid == os.getuid() and not info.st_mode & 0o022)
        require(info.st_mode & stat.S_IXUSR)
    require(re.fullmatch('[MF][1-5]', style))
    runs = [measure(Path(root), Path(manifest), style, n, listener) for n in THREADS]
    print(json.dumps(dict(style=style, sample_ms=SAMPLE_MS, runs=runs), allow_nan=False))


if __name__ == '__main__':
    try:
        main()
    except (Exception, KeyboardInterrupt):
        sys.exit('voice_bench: measurement failed')
