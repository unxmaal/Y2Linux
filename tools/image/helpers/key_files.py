"""The image's two key files, rendered from the templates beside this file with values that are
given as variables. A message names a variable, never its value."""
import os
from pathlib import Path
import re
from string import Template

TEMPLATES = Path(__file__).with_name('templates')
HEX = (r'[0-9a-f]{32}', '32 hex digits')
# (who speaks, path in the root, {variable: (form, in words)}, what an image without it lacks)
FILES = (
    ('lastfm', 'usr/share/reborn/lastfm-api.json',
     {'Y2_LASTFM_API_KEY': HEX, 'Y2_LASTFM_SHARED_SECRET': HEX}, 'the image has no Last.fm'),
    ('reports', 'usr/share/y2linux/report-upload.json',
     {'Y2_REPORT_UPLOAD_KEY': (r'[A-Za-z0-9_-]{32,128}', '32-128 URL-safe characters')},
     'the image saves reports but never uploads them'),
)
VARIABLES = tuple(name for _, _, names, _ in FILES for name in names)


def render(environ):
    """{path in the root: content} for the variables that are set and not empty."""
    rendered = {}
    for who, target, names, _ in FILES:
        missing = [name for name in names if not environ.get(name)]
        if len(missing) == len(names):
            continue
        if missing:
            raise SystemExit(f'{who}: {missing[0]} is missing or empty; give '
                             f'{" and ".join(names)}, or none of them')
        for name, (form, words) in names.items():
            if not re.fullmatch(form, environ[name]):
                raise SystemExit(f'{who}: {name} must be {words}')
        template = TEMPLATES / (target.rsplit('/', 1)[-1] + '.in')
        # The forms leave nothing that JSON would have to escape; the file is what
        # json.dump writes, without the template's last newline.
        rendered[target] = Template(template.read_text().rstrip('\n')).substitute(
            {name: environ[name] for name in names})
    return rendered


def say(rendered):
    """What the image will and will not have."""
    for who, target, names, without in FILES:
        if target in rendered:
            print(f'{who}: key included', flush=True)
        else:
            print(f'{who}: no key ({", ".join(names)} not set); {without}', flush=True)


def take(environ=None):
    """The values that are set, checked, and removed from environ so that no program started
    later has them unless it is given them."""
    environ = os.environ if environ is None else environ
    found = {name: environ.pop(name, '') for name in VARIABLES}
    found = {name: value for name, value in found.items() if value}
    render(found)
    return found
