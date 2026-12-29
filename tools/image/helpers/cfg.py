"""cfg.py full|third|codecs|small|tailscale|fonts|platform|reborn <in-dir> <out-dir> [public|private]: the
Config.in and defconfig each stage is given. A branch mode holds the third-party set and only that
branch's packages. public turns aptX off in every mode but third: the third-party stage is the
same for both codec sets (see codecs.sh)."""
import re, sys
from pathlib import Path
mode, src, dst = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
variant = sys.argv[4] if len(sys.argv) > 4 else 'private'
assert variant in ('public', 'private'), variant
dst.mkdir(parents=True, exist_ok=True)
OURS = (r'(Y2_CONNECTIVITY|Y2_GPU_CHECK|REBORN|Y2_PLATFORM|Y2_UPDATE|Y2_MTP|Y2_SESSION|Y2_HOME|Y2_TAILSCALE'
        r'|Y2_FONT_\w+)')
OUR_DIRS = (r'package/(y2-connectivity|y2-gpu-check|reborn|y2-platform|y2-update|y2-mtp'
            r'|y2-session|y2-home|y2-tailscale|y2-font-[\w-]+)/')
# What our packages `select`, stated so both configurations hold the same third-party set.
SELECTS = ['FFMPEG', 'FFMPEG_SWSCALE', 'SQLITE', 'ALSA_LIB', 'DBUS', 'UTIL_LINUX_LIBBLKID',
           'E2FSPROGS', 'LIBGLIB2', 'LIBSODIUM', 'JSON_C', 'ZLIB', 'LIBDRM']
# Only what Kconfig reads: a comment on one of our packages would build every third-party one again.
NOTE = re.compile(r'\s*(#(?! BR2_\w+ is not set$)|$)')
def read(name):
    return [l for l in (src/name).read_text().splitlines() if not NOTE.match(l)]
menu = [l + '\n' for l in read('Config.in')]
lines = [l for l in read('y2_production_defconfig')
         if not re.match(r'(# )?BR2_(CCACHE%s)' % ('' if mode == 'full' else '|JLEVEL'), l)]
if mode in ('third', 'codecs'):
    lines = [l for l in lines if not re.match(r'(# )?BR2_PACKAGE_' + OURS + r'[= ]', l)]
    lines += ['BR2_PACKAGE_%s=y' % s for s in SELECTS]
    (dst/'Config.in').write_text(''.join(l for l in menu
                                         if not re.search(OUR_DIRS, l)))
BRANCH = {'small': r'(Y2_CONNECTIVITY|Y2_GPU_CHECK|Y2_UPDATE|Y2_MTP|Y2_SESSION)',
          'tailscale': r'Y2_TAILSCALE', 'fonts': r'Y2_FONT_\w+',
          'platform': r'Y2_PLATFORM', 'reborn': r'REBORN'}
BRANCH_DIRS = {'small': r'package/(y2-connectivity|y2-gpu-check|y2-update|y2-mtp|y2-session)/',
               'tailscale': r'package/y2-tailscale/', 'fonts': r'package/y2-font-[\w-]+/',
               'platform': r'package/y2-platform/', 'reborn': r'package/reborn/'}
if mode in BRANCH:
    lines = [l for l in lines if not re.match(r'(# )?BR2_PACKAGE_' + OURS + r'[= ]', l)
             or re.match(r'(# )?BR2_PACKAGE_' + BRANCH[mode] + r'[= ]', l)]
    lines += ['BR2_PACKAGE_%s=y' % s for s in SELECTS]
    (dst/'Config.in').write_text(''.join(l for l in menu
                                         if not re.search(OUR_DIRS, l)
                                         or re.search(BRANCH_DIRS[mode], l)))
if variant == 'public' and mode != 'third':
    lines = [l for l in lines if not re.match(r'(# )?BR2_PACKAGE_Y2_CODEC_APTX[= ]', l)]
    lines += ['# BR2_PACKAGE_Y2_CODEC_APTX is not set']
# The root's stage gives make its job level; the file it writes keeps the commit's.
if mode != 'full':
    lines += ['BR2_JLEVEL=3']
(dst/'y2_production_defconfig').write_text('\n'.join(lines) + '\n')
