#!/usr/bin/env python3
"""The modules of tools/production/tests.sh that need no built image, side by side; for CI, before any build.

    tools/development/script-tests.py    # needs busybox (the player's shell), clang, qemu-arm, pyelftools, git and node
"""
# SPDX-License-Identifier: GPL-2.0-only
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import os
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
# They read the kernel's source, a finished build or the locked host environment. The image build runs them.
NEED_A_BUILD = set('''
    codec_clock connectivity cpu_c3_uart cpu_dvfs cpu_fix01 cpu_fix02 cpu_fix03 cpu_idle_completion dev_abi
    dev_foundation dev_i2c display_takeover dpm_stall_diagnostics emmc_layout gpu hardware_ceiling hp_level
    infra_pdn mmc_context mmc_transport power power03 production_handover production_storage release_tool
    sd_tuning speaker stock_msdos storage_ceiling storage_recovery suspend_audio watchdog_keepalive
'''.split())
TOOLS = ('busybox', 'clang', 'git', 'node', 'qemu-arm')


def modules():
    """Every module the release suite names."""
    lines = (ROOT/'tools/production/tests.sh').read_text().splitlines()
    return sorted(set(re.findall(r'\btests\.(test_[a-z0-9_]+)', '\n'.join(line for line in lines if not line.lstrip().startswith('#')))))


def run(module):
    environment = dict(os.environ, PYTHONPATH=f'{ROOT}:{ROOT}/tests')
    result = subprocess.run([sys.executable, '-m', 'unittest', f'tests.{module}'], cwd=ROOT, env=environment,
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors='replace')
    return module, result.returncode, result.stdout


def main():
    missing = [tool for tool in TOOLS if not shutil.which(tool)]
    if missing:
        sys.exit('script-tests: missing ' + ', '.join(missing))
    chosen = [module for module in modules() if module[5:] not in NEED_A_BUILD]
    with ThreadPoolExecutor(os.cpu_count()) as pool:
        results = list(pool.map(run, chosen))
    count = 0
    for module, code, output in results:
        found = re.search(r'^Ran (\d+) test', output, re.M)
        count += int(found[1]) if found else 0
        if code or not found:
            print(f'=== {module} ended with {code}\n{output}')
    failed = [module for module, code, output in results if code or not re.search(r'^Ran [1-9]', output, re.M)]
    print(f'{len(chosen)} modules, {count} tests, {len(NEED_A_BUILD)} modules left to the image build')
    if failed:
        sys.exit('SCRIPT TESTS FAIL ' + ' '.join(failed))
    print('SCRIPT TESTS OK')


if __name__ == '__main__':
    main()
