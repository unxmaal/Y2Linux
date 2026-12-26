"""cfg.py full|third|small|platform|reborn <in-dir> <out-dir>: the Config.in and defconfig each
stage is given. A branch mode holds the third-party set and only that branch's packages."""
import re, sys
from pathlib import Path
mode, src, dst = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
dst.mkdir(parents=True, exist_ok=True)
OURS = r'(Y2_CONNECTIVITY|Y2_GPU_CHECK|REBORN|Y2_PLATFORM|Y2_UPDATE|Y2_MTP|Y2_FONT_\w+)'
OUR_DIRS = (r'package/(y2-connectivity|y2-gpu-check|reborn|y2-platform|y2-update|y2-mtp'
            r'|y2-font-[\w-]+)/')
# What our packages `select`, stated so both configurations hold the same third-party set.
SELECTS = ['FFMPEG', 'FFMPEG_SWSCALE', 'SQLITE', 'ALSA_LIB', 'DBUS', 'UTIL_LINUX_LIBBLKID',
           'E2FSPROGS', 'LIBGLIB2', 'LIBSODIUM', 'JSON_C', 'ZLIB', 'LIBDRM']
lines = [l for l in (src/'y2_production_defconfig').read_text().splitlines()
         if not re.match(r'(# )?BR2_(CCACHE|JLEVEL)', l)]
if mode == 'third':
    lines = [l for l in lines if not re.match(r'(# )?BR2_PACKAGE_' + OURS + r'[= ]', l)]
    lines += ['BR2_PACKAGE_%s=y' % s for s in SELECTS]
    (dst/'Config.in').write_text(''.join(l for l in (src/'Config.in').read_text().splitlines(True)
                                         if not re.search(OUR_DIRS, l)))
BRANCH = {'small': r'(Y2_CONNECTIVITY|Y2_GPU_CHECK|Y2_UPDATE|Y2_MTP|Y2_FONT_\w+)',
          'platform': r'Y2_PLATFORM', 'reborn': r'REBORN'}
BRANCH_DIRS = {'small': r'package/(y2-connectivity|y2-gpu-check|y2-update|y2-mtp|y2-font-[\w-]+)/',
               'platform': r'package/y2-platform/', 'reborn': r'package/reborn/'}
if mode in BRANCH:
    lines = [l for l in lines if not re.match(r'(# )?BR2_PACKAGE_' + OURS + r'[= ]', l)
             or re.match(r'(# )?BR2_PACKAGE_' + BRANCH[mode] + r'[= ]', l)]
    lines += ['BR2_PACKAGE_%s=y' % s for s in SELECTS]
    (dst/'Config.in').write_text(''.join(l for l in (src/'Config.in').read_text().splitlines(True)
                                         if not re.search(OUR_DIRS, l)
                                         or re.search(BRANCH_DIRS[mode], l)))
lines += ['BR2_JLEVEL=3']
(dst/'y2_production_defconfig').write_text('\n'.join(lines) + '\n')
