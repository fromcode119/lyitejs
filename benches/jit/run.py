"""Per-iteration cost of small programs: lyite with the machine-code tier off and on, against Node with and without its JIT.

    node benches/jit/gen.ts <dir>/n<N> <N>          # for N = 0, the loop count lyite runs and the one Node runs
    B=target/release/lyite D=<dir> python3 benches/jit/run.py nums nested hash

`D` holds the n<N> folders; `LN` and `NN` are the loop counts for lyite and for Node's JIT (the interpreters need
fewer to be measured). Each figure is the CPU time of the run less that of a run of 0 loops, over the loops.
"""
import os
import resource
import statistics
import subprocess
import sys

D = os.environ['D']
B = os.environ['B']
LN = int(os.environ.get('LN', 3000000))
NN = int(os.environ.get('NN', 20000000))
ROUNDS = int(os.environ.get('ROUNDS', 3))


def cpu(cmd, env=None):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    out = subprocess.run(cmd, capture_output=True, check=True, env={**os.environ, **(env or {})}).stdout
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    used = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
    return used * 1000, out


def lyite(n, name, jit):
    d = f'{D}/n{n}/{name}'
    return cpu([B, 'logic', d + '/program.json', 'page', d + '/call.json'], {'LYITE_JIT': jit})


def node(n, name, flags):
    src = open(f'{D}/n{n}/{name}/app.ts').read().replace('export ', '', 1)
    return cpu(['node', *flags, '-e', src + '; console.log(String(page()))'])


for name in sys.argv[1:]:
    off, on, jit, jitless = [], [], [], []
    for _ in range(ROUNDS):
        a, b = lyite(LN, name, '0'), lyite(LN, name, os.environ.get('MODE', '64'))
        assert a[1] == b[1], (name, a[1], b[1])
        start = lyite(0, name, '0')[0]
        off.append((a[0] - start) / LN * 1e6)
        on.append((b[0] - start) / LN * 1e6)
        jit.append((node(NN, name, [])[0] - node(0, name, [])[0]) / NN * 1e6)
        jitless.append((node(LN, name, ['--jitless'])[0] - node(0, name, ['--jitless'])[0]) / LN * 1e6)
    o, j, n, l = map(statistics.median, (off, on, jit, jitless))
    print(f'{name:9s} lyite interp {o:7.1f}  lyite jit {j:7.1f} ns/iter ({o / max(j, .01):5.1f}x)'
          f'   node jit {n:6.1f}  node jitless {l:6.1f}   lyite jit / node jit x{j / max(n, .01):5.1f}')
