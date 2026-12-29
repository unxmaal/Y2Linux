"""The record of the program in front (/run/y2/front.json) as the session daemon writes it."""
import json

RECORD = '/run/y2/front.json'


def record(pid, ticks, control='/run/reborn/control.sock'):
    who = {'pid': pid, 'start_ticks': ticks}
    return json.dumps({'schema': 1, 'id': 'reborn', 'role': 'home', 'exec': '/usr/bin/reborn', 'program': who,
                       'client': who, 'session': {'pid': 0, 'start_ticks': 0}, 'control': control}) + '\n'
