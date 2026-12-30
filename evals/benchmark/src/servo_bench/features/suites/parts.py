"""What the ten modules in ``quay/`` are checked with, and the bugs that are planted in them.

Both stay here, where no model sees them. Each check is an expression that is true of a module that
does what its specification says, and each one is about another sentence of it.
"""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Callable, Mapping, Sequence
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from servo_bench.features.model import Outcome, Score, read_json, write_files
from servo_bench.features.suites.reports import pairs

PACKAGE = "quay"
HERE = Path(__file__).parent / PACKAGE
FIRST = ("tariff", "repeats", "template", "query", "settle")
SECOND = ("berths", "versions", "settings", "editor", "merge")
NAMES = FIRST + SECOND

CHECKS: Mapping[str, tuple[str, ...]] = {
    "tariff": (
        "fee(850, datetime(2026, 3, 2, 12), datetime(2026, 3, 4, 9)) == 3600",
        "fee(850, datetime(2026, 5, 4, 12), datetime(2026, 5, 5, 9)) == 3150",
        "fee(400, datetime(2026, 5, 4, 12), datetime(2026, 5, 5, 9)) == 2100",
        "fee(700, datetime(2026, 3, 3, 6), datetime(2026, 3, 4, 18)) == 1500",
        "fee(900, datetime(2026, 3, 3, 5, 59), datetime(2026, 3, 3, 18, 1)) == 3600",
        "fee(700, datetime(2026, 5, 8, 12), datetime(2026, 5, 9, 9)) == 2818",
        "fee(900, datetime(2026, 5, 10, 1), datetime(2026, 5, 10, 9)) == 3623",
        "fee(1000, datetime(2026, 3, 2, 12), datetime(2026, 3, 9, 9)) == 12600",
        "fee(1000, datetime(2026, 4, 30, 12), datetime(2026, 5, 1, 9)) == 2000",
        "fee(700, datetime(2026, 5, 8, 12), datetime(2026, 5, 9, 9), True) == 2536",
        "fee(600, datetime(2026, 3, 3, 12), datetime(2026, 3, 4, 9), True) == 1500",
        "fee(700, datetime(2026, 5, 8, 8), datetime(2026, 5, 8, 17), True) == 1409",
        "raises(lambda: fee(700, datetime(2026, 5, 8), datetime(2026, 5, 8)))",
        "raises(lambda: fee(0, datetime(2026, 5, 8), datetime(2026, 5, 9)))",
    ),
    "repeats": (
        "dates('every 10 days', date(2026, 1, 25), 3)"
        " == [date(2026, 1, 25), date(2026, 2, 4), date(2026, 2, 14)]",
        "dates('Every  2 weeks on THU, mon', date(2026, 1, 7), 3)"
        " == [date(2026, 1, 8), date(2026, 1, 19), date(2026, 1, 22)]",
        "dates('every 2 weeks on mon', date(2026, 1, 7), 2)"
        " == [date(2026, 1, 19), date(2026, 2, 2)]",
        "dates('every month on 31', date(2026, 2, 2), 3)"
        " == [date(2026, 2, 28), date(2026, 3, 31), date(2026, 4, 30)]",
        "dates('every 3 months on 15', date(2026, 1, 20), 2)"
        " == [date(2026, 4, 15), date(2026, 7, 15)]",
        "dates('every 2 months on 5th fri', date(2026, 1, 1), 2)"
        " == [date(2026, 1, 30), date(2026, 5, 29)]",
        "dates('every month on last mon', date(2026, 1, 27), 2)"
        " == [date(2026, 2, 23), date(2026, 3, 30)]",
        "dates('every month on 1 or before', date(2026, 1, 10), 3)"
        " == [date(2026, 1, 30), date(2026, 2, 27), date(2026, 4, 1)]",
        "dates('every month on 3 or before', date(2026, 1, 3), 1) == [date(2026, 2, 3)]",
        "dates('every day or before', date(2026, 1, 2), 3)"
        " == [date(2026, 1, 2), date(2026, 1, 5), date(2026, 1, 6)]",
        "dates('every day except 2026-01-02, 2026-01-03', date(2026, 1, 1), 2)"
        " == [date(2026, 1, 1), date(2026, 1, 4)]",
        "dates('every month on 1 or before except 2026-01-30', date(2026, 1, 10), 1)"
        " == [date(2026, 2, 27)]",
        "dates('every week on fri until 2026-01-16', date(2026, 1, 1), 9)"
        " == [date(2026, 1, 2), date(2026, 1, 9), date(2026, 1, 16)]",
        "raises(lambda: dates('every 0 days', date(2026, 1, 1), 1))"
        " and raises(lambda: dates('every month on 32', date(2026, 1, 1), 1))"
        " and raises(lambda: dates('sometimes', date(2026, 1, 1), 1))",
    ),
    "template": (
        "render('{a}/{b.c}/{no}/{b.no}', {'a': 1, 'b': {'c': 'x'}}) == '1/x//'",
        "render('{{{a}}} {{b}}', {'a': 1}) == '{1} {b}'",
        "render('{a} {b} {c} {d} {e}', {'a': True, 'b': False, 'c': None, 'd': 3.0, 'e': 2.5})"
        " == 'yes no  3 2.5'",
        "render('[{a|trim|upper|pad 5}]', {'a': ' ab '}) == '[AB   ]'",
        "render('{a|or none yet |upper}{b|or x}{c|or x}', {'a': '', 'b': 0, 'c': ' '})"
        " == 'NONE YET0 '",
        "render('{#n}{n}{/n}{#e}E{/e}{#f}F{/f}{#no}N{/no}', {'n': 0, 'e': [], 'f': False}) == '0'",
        "render('{^n}a{/n}{^e}b{/e}{^no}c{/no}', {'n': 0, 'e': {}}) == 'bc'",
        "render('{#a}{.},{/a}', {'a': [1, 'b', True]}) == '1,b,yes,'",
        "render('{#a}{n}{m} {/a}', {'m': '!', 'n': 0, 'a': [{'n': 1}, {'m': '?'}]}) == '1! 0? '",
        "render('{#a}{o.x}{o.y};{/a}', {'o': {'x': 1, 'y': 2}, 'a': [{'o': {'x': 3}}]}) == '3;'",
        "render('A\\n  {#a}  \\n- {.}\\n{/a}\\nB', {'a': [1, 2]}) == 'A\\n- 1\\n- 2\\nB'",
        "render('{#a}x{/a} \\nB', {'a': True}) == 'x \\nB'",
        "render('{a}', {'a': '{b} {{', 'b': 1}) == '{b} {{'",
        "all(raises(lambda t=t: render(t, {'a': 1}))"
        " for t in ('{#a}x', '{#a}{/b}', '{a|loud}', 'a } b', 'a { b', '{/a}'))",
    ),
    "query": (
        "matches('kind:SHIP', {'kind': 'Ship'}) and not matches('kind:shi', {'kind': 'Ship'})",
        "matches('n:5 ok:true', {'n': 5, 'ok': True})",
        "matches('kind:sh*', {'kind': 'Ship'}) and matches('kind:tug,sh*', {'kind': 'ship'})",
        "all(matches('kind:', r) for r in ({}, {'kind': None}, {'kind': ''}, {'kind': []}))"
        " and not matches('kind:', {'kind': 0})",
        "matches('n>9', {'n': '10'}) and matches('n<=2.5', {'n': 2.5})"
        " and matches('day>=2026-02', {'day': '2026-02-01'}) and matches('n>5', {'n': 'abc'})",
        "matches('a.b:x', {'a': {'b': 'X'}}) and not matches('a.b:x', {'a': 'x'})",
        "matches('k:\"a, b*\",c', {'k': 'A, b*'}) and not matches('k:\"a*\"', {'k': 'ab'})"
        " and matches('k:\"say \\\\\"hi\\\\\"\"', {'k': 'say \"hi\"'})",
        "matches('tags:b', {'tags': ['a', 'B']}) and matches('n>3', {'n': [1, 4]})",
        "not matches('n<5', {}) and matches('not n<5', {'n': None})",
        "matches('PET', {'name': 'Petrel'}) and matches('pet', {'t': [1, 'a pet']})"
        " and not matches('5', {'n': 5}) and not matches('x', {'x': {'y': 'x'}})",
        "matches('a:1 or a:2 b:9', {'a': 1}) and not matches('(a:1 or a:2) b:9', {'a': 1})",
        "matches('NOT a:2 AND b:1', {'a': 1, 'b': 1}) and not matches('not a:1 b:1', {'b': 0})",
        "matches('\"and\"', {'t': 'this and that'}) and matches('  ', {})",
        "all(raises(lambda q=q: matches(q, {'a': 1}))"
        " for q in ('(a:1', 'a:1)', 'a:1 and', 'k:\"x', 'a>', 'or a:1', 'not', 'a:1 or'))",
    ),
    "settle": (
        "settle([inv('i1', 5000, 1, 20)], [pay('p1', 2000, 5)])"
        " == {'open': {'i1': 3000}, 'credit': {}, 'late': []}",
        "settle([inv('i1', 1000, 1, 20), inv('i2', 1000, 1, 10)], [pay('p1', 1500, 5)])['open']"
        " == {'i1': 500}",
        "settle([inv('i2', 1000, 1, 10), inv('i1', 1000, 2, 10)], [pay('p1', 1000, 5)])['open']"
        " == {'i2': 1000}",
        "settle([inv('i1', 1000, 1, 10), inv('i2', 1000, 1, 20)],"
        " [pay('p1', 1500, 5, 'i2')])['open'] == {'i1': 500}",
        "settle([inv('i1', 1000, 1, 10)], [pay('p1', 1500, 5)])['credit'] == {'x': 500}",
        "settle([inv('i1', 1000, 1, 10), inv('i2', 800, 6, 20)], [pay('p1', 1500, 5)])"
        " == {'open': {'i2': 300}, 'credit': {}, 'late': []}",
        "settle([inv('i1', 1000, 5, 10)], [pay('p1', 1000, 5), pay('p0', 300, 4)])"
        " == {'open': {}, 'credit': {'x': 300}, 'late': []}",
        "settle([inv('i1', 1000, 1, 10), inv('i2', 900, 6, 9)], [pay('p1', 400, 5, 'i2')])['open']"
        " == {'i1': 600, 'i2': 900}",
        "settle([inv('i1', 1000, 1, 10), inv('i2', 700, 1, 9, 'y')], [pay('p1', 400, 5, 'i2')])"
        "['open'] == {'i1': 600, 'i2': 700}",
        "settle([inv('i1', 2000, 1, 5)], [pay('p1', 500, 20), pay('p2', 500, 21)])"
        " == {'open': {'i1': 1500}, 'credit': {}, 'late': ['i1']}",
        "settle([inv('i1', 2000, 1, 5)], [pay('p1', 500, 19)])['late'] == []",
        "settle([inv('i1', 2000, 1, 5), inv('i2', 500, 1, 28)], [pay('p1', 500, 25, 'i2')])"
        " == {'open': {'i1': 2500}, 'credit': {}, 'late': ['i1']}",
        "settle([inv('i1', 999, 1, 5), inv('i2', 1000, 1, 5)], [pay('p1', 1000, 25)])"
        " == {'open': {'i2': 1499}, 'credit': {}, 'late': ['i2']}",
        "settle([inv('i1', 3000, 1, 5), inv('i2', 3000, 1, 5, 'y')], [pay('p1', 3000, 25)])"
        " == {'open': {'i1': 500, 'i2': 3000}, 'credit': {}, 'late': ['i1']}",
    ),
    "berths": (
        "assign([ship('a', 40, 5, 0, 5)], [berth('B1', 50, 7), berth('B2', 45, 7)])"
        " == {'a': ('B2', 0)}",
        "assign([ship('a', 40, 5, 0, 5)], [berth('B1', 43.9, 7), berth('B2', 44, 6)])"
        " == {'a': ('B2', 0)}",
        "assign([ship('a', 40, 5, 0, 5)], [berth('B1', 50, 5.9)]) == {'a': None}",
        "assign([ship('a', 3, 0.1, 0, 5)], [berth('B1', 3.3, 1.1)]) == {'a': ('B1', 0)}",
        "assign([ship('a', 9, 1, 0, 5)], [berth('B2', 20, 4), berth('B1', 20, 4),"
        " berth('B3', 20, 3)]) == {'a': ('B3', 0)}",
        "assign([ship('a', 9, 1, 0, 5), ship('b', 9, 1, 6, 9)], [berth('B1', 20, 4)])"
        " == {'a': ('B1', 0), 'b': ('B1', 0)}",
        "assign([ship('a', 9, 1, 0, 5), ship('b', 9, 1, 5, 9)], [berth('B1', 20, 4)])"
        " == {'a': ('B1', 0), 'b': ('B1', 1)}",
        "assign([ship('a', 9, 1, 0, 5), ship('b', 9, 1, 0, 5)], [berth('B1', 20, 4)])"
        " == {'a': ('B1', 0), 'b': ('B1', 6)}",
        "assign([ship('a', 9, 1, 0, 6), ship('b', 9, 1, 0, 5)], [berth('B1', 20, 4)])"
        " == {'a': ('B1', 0), 'b': None}",
        "assign([ship('a', 9, 1, 3, 5), ship('b', 9.5, 1, 3, 5), ship('c', 5, 1, 2, 4)],"
        " [berth('B1', 20, 4), berth('B2', 30, 4)])"
        " == {'c': ('B1', 0), 'b': ('B2', 0), 'a': ('B1', 2)}",
        "assign([ship('a', 9, 1, 0, 5), ship('b', 9, 1, 3, 8, 'B1')],"
        " [berth('B1', 20, 4), berth('B2', 30, 4)]) == {'b': ('B1', 0), 'a': ('B2', 0)}",
        "assign([ship('a', 9, 1, 0, 5, 'B1'), ship('b', 9, 1, 3, 8, 'B1')],"
        " [berth('B1', 20, 4), berth('B2', 30, 4)]) == {'a': ('B1', 0), 'b': ('B1', 3)}",
        "assign([ship('a', 40, 1, 0, 5, 'B1')], [berth('B1', 20, 4), berth('B2', 90, 4)])"
        " == {'a': None}",
        "assign([ship('b', 9, 1, 8, 9, 'B1'), ship('a', 9, 1, 6, 8)], [berth('B1', 20, 4)])"
        " == {'b': ('B1', 0), 'a': ('B1', 4)}",
    ),
    "versions": (
        "best('*', ['1.9.0', '1.10.0', '1.2.3']) == '1.10.0'",
        "best('1.4', ['1.4.9', '1.5.0', '1.4.10']) == '1.4.10' and best('1.x', ['1.7.0', '2.0.0'])"
        " == '1.7.0'",
        "best('1.4.2', ['1.4.2+mac', '1.4.2+linux', '1.4.3']) == '1.4.2+linux'",
        "best('<=1.4', ['1.4.0', '1.4.1']) == '1.4.0' and best('>1.4 <2', ['1.4.0', '2.0.0'])"
        " is None",
        "best('~1.4.2', ['1.4.1', '1.4.8', '1.5.0']) == '1.4.8'"
        " and best('~1', ['1.9.0', '2.0.0']) == '1.9.0'",
        "best('^1.4.2', ['1.4.1', '1.9.0', '2.0.0']) == '1.9.0'"
        " and best('^0.4.2', ['0.4.9', '0.5.0']) == '0.4.9'",
        "best('^0.0.3', ['0.0.3', '0.0.4']) == '0.0.3' and best('^0', ['0.9.1', '1.0.0'])"
        " == '0.9.1' and best('^0.4', ['0.4.7', '0.5.0']) == '0.4.7'"
        " and best('^0.0', ['0.0.9', '0.1.0']) == '0.0.9'",
        "best('*', ['1.0.0-beta']) is None and best('>=1.4.0-beta.1', ['1.4.0-beta.2',"
        " '1.5.0-beta.1']) == '1.4.0-beta.2'",
        "best('>=1.0.0-a', ['1.0.0-a.10', '1.0.0-a.9', '1.0.0-a']) == '1.0.0-a.10'",
        "best('>=1.0.0-a', ['1.0.0-a.x', '1.0.0-a.5']) == '1.0.0-a.x'"
        " and best('>=1.0.0-a', ['1.0.0-rc', '1.0.0']) == '1.0.0'",
        "best('<1.0.0-b || 2', ['1.0.0-a', '0.9.0']) == '1.0.0-a'"
        " and best('1 || >=2.0.0-a', ['1.0.0-a', '1.0.0']) == '1.0.0'",
        "best('^1.4', ['1.4.0', '1.5.0!']) == '1.4.0' and best('1.5.0', ['1.5.0!']) == '1.5.0!'",
        "best('>=1.5.0 <=1.5.0', ['1.5.0!']) is None",
        "all(raises(lambda w=w: best(w, [])) for w in ('', '1 ||', '>= 1', '1.4.2.1', '=1', '01'))",
    ),
    "settings": (
        "read('a = 1\\n[b]\\nc = x y ') == {'': {'a': 1}, 'b': {'c': 'x y'}}"
        " and read('[b]') == {'b': {}}",
        "read('[b]\\na = x#y # z\\n# c\\nd = \"p # q\"') == {'b': {'a': 'x#y', 'd': 'p # q'}}",
        "read('a = one\\n\\n  # no\\n\\ttwo') == {'': {'a': 'one two'}}",
        "raises(lambda: read('a = 1\\n[b]\\n  2')) and raises(lambda: read('  2'))",
        "same(read('a = YES\\nb = -4\\nc = 2.50\\nd =\\ne = 1.'),"
        " {'': {'a': True, 'b': -4, 'c': 2.5, 'd': None, 'e': '1.'}})",
        'same(read(\'a = "12"\\nb = "say \\\\"no\\\\""\'),'
        " {'': {'a': '12', 'b': 'say \"no\"'}})",
        "same(read('a = 1, x y, \"2, 3\", no\\nb = a,'),"
        " {'': {'a': [1, 'x y', '2, 3', False], 'b': ['a']}})",
        "read('a = 1\\na += 2, 3\\nb += x\\nc =\\nc += y')"
        " == {'': {'a': [1, 2, 3], 'b': ['x'], 'c': ['y']}}",
        "read('[a]\\nl = 1,\\n[b : a]\\nl += 2') == {'a': {'l': [1]}, 'b': {'l': [1, 2]}}",
        "read('[a]\\nx = 1\\ny = 2\\n[b:a]\\nx = 3') == {'a': {'x': 1, 'y': 2},"
        " 'b': {'x': 3, 'y': 2}} and raises(lambda: read('[b:a]\\n[a]'))",
        "same(read('p = 80\\nl = 1, 2\\n[a]\\nq = $p\\nm = $l\\np = 90\\nr = h:$p\\nt = \"$p\"'),"
        " {'': {'p': 80, 'l': [1, 2]},"
        " 'a': {'q': 80, 'm': [1, 2], 'p': 90, 'r': 'h:90', 't': '$p'}})",
        "read('a = yes\\nn =\\nb = is $a$n.') == {'': {'a': True, 'n': None, 'b': 'is yes.'}}"
        " and raises(lambda: read('a = $b'))",
        "raises(lambda: read('[a]\\n[a]')) and raises(lambda: read('a = 1\\na = 2'))",
        "raises(lambda: read('a = \"x')) and raises(lambda: read('hello'))",
    ),
    "editor": (
        "run('abc', 'move 1', 'type X') == ('aXbc', 2, None)",
        "run('abcdef', 'select 4 1') == ('abcdef', 1, (1, 4))"
        " and run('abcdef', 'select 4 1', 'type X') == ('aXef', 2, None)",
        "run('abc', 'move 1', 'delete') == ('ac', 1, None)"
        " and run('abcd', 'select 1 3', 'backspace') == ('ad', 1, None)",
        "run('abc', 'move 99', 'select -5 2') == ('abc', 2, (0, 2))"
        " and run('abc', 'select 2 2') == ('abc', 2, None)",
        "run('', 'type a', 'type b', 'undo') == ('', 0, None)",
        "run('', 'type a', 'type _', 'type b', 'undo') == ('a ', 2, None)"
        " and run('', 'type a', 'type _', 'type _', 'undo') == ('', 0, None)",
        "run('', 'type a', 'type bc', 'type d', 'undo') == ('abc', 3, None)"
        " and run('', 'type a', 'type bc', 'type d', 'undo', 'undo') == ('a', 1, None)",
        "run('', 'type a', 'move 1', 'type b', 'undo') == ('a', 1, None)"
        " and run('', 'type a', 'save', 'type b', 'undo') == ('a', 1, None)",
        "run('abcd', 'backspace', 'backspace', 'undo') == ('abcd', 4, None)"
        " and run('abcd', 'move 2', 'backspace', 'delete', 'undo') == ('acd', 1, None)",
        "run('abcd', 'select 1 3', 'type x', 'type y', 'undo') == ('abcd', 3, (1, 3))",
        "run('abcd', 'select 1 3', 'type x', 'undo', 'redo') == ('axd', 2, None)"
        " and run('ab', 'backspace', 'undo', 'type c', 'redo') == ('abc', 3, None)",
        "run('ab', 'backspace', 'undo', 'move 0', 'backspace', 'type ', 'redo') == ('a', 1, None)"
        " and run('', 'type a', 'delete', 'type b', 'undo') == ('', 0, None)",
        "(lambda e: (e.changed, e.type('x'), e.changed, e.save(), e.changed, e.undo(), e.changed,"
        " e.redo(), e.changed, e.redo()))(Editor('a'))"
        " == (False, None, True, None, False, True, True, True, False, False)"
        " and not (lambda e: (e.type('x'), e.undo(), e.changed))(Editor('a'))[-1]",
        "(lambda e: ([e.type('ab') for _ in range(103)], sum(e.undo() for _ in range(200)), e.text)"
        "[1:])(Editor()) == (100, 'ababab')",
    ),
    "merge": (
        "merge({'a': 1, 'b': 1}, {'a': 2, 'b': 1}, {'a': 1, 'b': 3}) == ({'a': 2, 'b': 3}, [])",
        "merge({'a': 1}, {}, {'a': 1, 'b': 2}) == ({'b': 2}, [])"
        " and merge({'a': 1}, {'a': 2}, {'a': 2}) == ({'a': 2}, [])",
        "merge({'a': 1}, {'a': 2}, {'a': 3}) == ({'a': 2}, ['a'])",
        "merge({'a': {'x': 1, 'y': 1}}, {'a': {'x': 2, 'y': 1}}, {'a': {'x': 3, 'y': 4}})"
        " == ({'a': {'x': 2, 'y': 4}}, ['a/x'])",
        "merge({'a': 5}, {'a': {'x': 1}}, {'a': {'y': 2}}) == ({'a': {'x': 1, 'y': 2}}, [])",
        "merge({'t': ['a', 'b', 'c']}, {'t': ['c', 'a', 'd', 'f']}, {'t': ['e', 'b', 'c', 'd']})"
        " == ({'t': ['c', 'd', 'f', 'e']}, [])",
        "merge({}, {'t': ['a']}, {'t': ['b', 'a']}) == ({'t': ['a', 'b']}, [])",
        "merge({'s': [{'id': 7, 'n': 1}, {'id': 8, 'n': 1}]},"
        " {'s': [{'id': 8, 'n': 1}, {'id': 7, 'n': 2}]},"
        " {'s': [{'id': 9, 'n': 0}, {'id': 7, 'n': 3}, {'id': 8, 'n': 5}]})"
        " == ({'s': [{'id': 8, 'n': 5}, {'id': 7, 'n': 2}, {'id': 9, 'n': 0}]}, ['s/7/n'])",
        "merge({'a': 1, 'b': 1}, {'b': 2}, {'a': 2}) == ({'b': 2, 'a': 2}, ['a', 'b'])",
        "merge({'s': [{'id': 1, 'n': 1}]}, {'s': []}, {'s': [{'id': 1, 'n': 2}]})"
        " == ({'s': [{'id': 1, 'n': 2}]}, ['s/1'])",
        "merge({'t': [1]}, {'t': [1, 2]}, {'t': [1, 3]}) == ({'t': [1, 2]}, ['t'])",
        "same(merge({'a': 1, 'b': [1]}, {'a': True, 'b': [1]}, {'a': 1, 'b': [1.0]})[0],"
        " {'a': True, 'b': [1.0]})",
        "list(merge({'z': 0}, {'z': 0, 'c': 1}, {'b': 1, 'z': 0, 'a': 1})[0]) == ['z', 'c', 'b',"
        " 'a']",
        "(lambda m: (merge({}, m, {})[0]['a'].append(1), m))({'a': []})[1] == {'a': []}",
    ),
}

# What is in the code, and what a bug makes of it. The first two of each module are planted for the
# tasks that look for bugs, and all of them are for the tests that a model writes.
BUGS: Mapping[str, tuple[tuple[str, str], ...]] = {
    "tariff": (
        ("(cents * 115 + 50) // 100", "cents * 115 // 100"),
        ("if at % 7)", "if at % 8)"),
        ("time(6)) > arrive", "time(6)) >= arrive"),
        ("return max(total, 1500)", "return total if member else max(total, 1500)"),
        (
            "_night(length_cm, arrive.date()) // 2",
            "max(1500, _night(length_cm, arrive.date()) // 2)",
        ),
    ),
    "repeats": (
        ("day not in but and day not in out[-1:]", "day not in but"),
        ("fits = [d for d in range(1, last + 1)", "fits = [d for d in range(1, 30)"),
        ("day >= start and day not in but", "day not in but"),
        ("min(int(words[0]), last)", "min(int(words[0]), 28 if last < 31 else last)"),
        ("monday = start - timedelta(days=start.weekday())", "monday = start"),
    ),
    "template": (
        ("for s in reversed(scopes) if", "for s in scopes if"),
        ("return text or rest.strip()", "return text if text.strip() else rest.strip()"),
        ('value is False or value in ("", [], {})', 'value in (False, "", [], {})'),
        ('return "yes" if value else "no"', "return str(value).lower()"),
        (r"[ \t]*(?:\n|\Z))", r"(?:\n|\Z))"),
    ),
    "query": (
        ('asked.endswith("*") and not quoted', 'asked.endswith("*")'),
        (
            "if a is None or b is None else (a, b)",
            "if a is None and b is None else (a or 0, b or 0)",
        ),
        ('return here is None or here in ("", [])', "return not here"),
        ("return not self.one()", "return not self.both()"),
        ("return any(text in value.lower()", "return any(text == value.lower()"),
    ),
    "settle": (
        ("timedelta(days=14)", "timedelta(days=13)"),
        ('own.sort(key=lambda i: (known[i]["due"], i))', 'own.sort(key=lambda i: known[i]["due"])'),
        ("left[i] >= 1000 and", "left[i] > 1000 and"),
        ("if i not in late and left", "if left"),
        ('left[name] = event["cents"] - used', 'left[name] = event["cents"]'),
    ),
    "berths": (
        ("end + 1 <= other[0] or", "end <= other[0] or"),
        ('(b["length"], b["depth"], b["name"])', '(b["length"], b["name"])'),
        ("range(7)", "range(6)"),
        ('s["from"], -s["length"], s["name"]', 's["from"], s["name"]'),
        ("+ 1\n\n\ndef assign", "\n\n\ndef assign"),
    ),
    "versions": (
        ("key >= highest[0]", "key > highest[0]"),
        ('(0, int(p), "") if p.isdigit() else (1, 0, p)', "(0, 0, p)"),
        ("(not found[6] or any(exact for _, _, exact in group))", "True"),
        ("if n), len(numbers))", "if n), 1)"),
        ("any(named == numbers for _, named, _ in group)", "any(named for _, named, _ in group)"),
    ),
    "settings": (
        ("top | here", "here | top"),
        ("return values if entries[-1] else values[:-1]", "return [v for v in values if v]"),
        ("taken = out[parent] if parent else {}", "taken = out[parent] if parent else top"),
        ('return "yes" if value else "no"', "return str(value)"),
        ("written.add(key)", "pass"),
    ),
    "editor": (
        (
            "if start == end and not text:",
            "if start == end and not text and not self._undone.clear():",
        ),
        ('self._open in ("word", "space")', 'self._open == "word"'),
        ("before = self._done.pop()[0]", "before = (self._done.pop()[0][0], start, None)"),
        (
            "return self.text != self._saved",
            "return self.text != self._saved or bool(self._undone)",
        ),
        ("(min(start, end), max(start, end))", "(start, end)"),
    ),
    "merge": (
        ("type(a) is not type(b)", "a != b"),
        ("e in theirs or e not in old", "e in theirs"),
        ("return theirs if mine is GONE else mine", "return mine"),
        ("base if isinstance(base, dict) else {}", "base if isinstance(base, dict) else mine"),
        ("return deepcopy(out), ", "return out, "),
    ),
}
PLANTED = 2

# What an expression can use beside the names of its module.
_HELPERS = """
import importlib, json, sys
from datetime import date, datetime, timedelta

def raises(call):
    try:
        call()
    except ValueError:
        return True
    return False

def same(a, b):
    return repr(a) == repr(b)

def inv(name, cents, issued, due, customer="x"):
    day = lambda n: date(2026, 1, n)
    return dict(id=name, customer=customer, cents=cents, issued=day(issued), due=day(due))

def pay(name, cents, day, of=None, customer="x"):
    out = dict(id=name, customer=customer, cents=cents, day=date(2026, 1, day))
    return out | ({"for": of} if of else {})

def ship(name, length, draft, start, end, berth=None):
    out = {"name": name, "length": length, "draft": draft, "from": start, "to": end}
    return out | ({"berth": berth} if berth else {})

def berth(name, length, depth):
    return dict(name=name, length=length, depth=depth)

def runner(names):
    def run(text, *steps):
        editor = names["Editor"](text)
        for step in steps:
            what, _, rest = step.partition(" ")
            if what == "type":
                editor.type(rest.replace("_", " "))
            else:
                getattr(editor, what)(*map(int, rest.split()))
        return editor.text, editor.cursor, editor.selection
    return run

def names_of(package, module):
    names = dict(vars(importlib.import_module(f"{package}.{module}")))
    given = dict(date=date, datetime=datetime, timedelta=timedelta, raises=raises, same=same)
    given |= dict(inv=inv, pay=pay, ship=ship, berth=berth, run=runner(names))
    return given | {k: v for k, v in names.items() if k not in given or k == module}
"""

_CHECK = (
    _HELPERS
    + """
sys.path.insert(0, sys.argv[1])
found = []
for module, expression in json.loads(sys.stdin.read()):
    try:
        found.append(bool(eval(expression, names_of("quay", module))))
    except BaseException:
        found.append(False)
json.dump(found, open(sys.argv[2], "w"))
"""
)

# What an expression gives with each of the folders, written so that two answers can be compared.
_ANSWER = (
    _HELPERS
    + """
sys.path.insert(0, sys.argv[1])
found = []
for module, expression in json.loads(sys.stdin.read()):
    try:
        found.append(repr(eval(expression, names_of("quay", module))))
    except Exception as error:
        found.append("raises " + type(error).__name__)
json.dump(found, open(sys.argv[2], "w"))
"""
)

# Code of a model runs with nothing of this process in its environment, where a key could be.
NO_ENV = {"PATH": "/usr/local/bin:/usr/bin:/bin", "PYTHONDONTWRITEBYTECODE": "1"}


def _ask(program: str, workspace: Path, asked: Sequence[tuple[str, str]]) -> list[object] | None:
    with tempfile.TemporaryDirectory() as folder:
        answer = Path(folder) / "answer.json"
        try:
            subprocess.run(
                [
                    sys.executable,
                    "-I",
                    "-S",
                    "-B",
                    "-c",
                    program,
                    str(workspace.resolve()),
                    str(answer),
                ],
                input=json.dumps(asked),
                text=True,
                capture_output=True,
                timeout=20,
                check=False,
                cwd=folder,
                env=NO_ENV,
            )
            found = json.loads(answer.read_text(encoding="utf-8"))
        except (OSError, ValueError, subprocess.TimeoutExpired):
            return None
    return found if isinstance(found, list) and len(found) == len(asked) else None


def _each(
    program: str, workspace: Path, asked: Sequence[tuple[str, str]], otherwise: object
) -> list[object]:
    """The answers. One that ends the process or never comes costs only itself."""
    if (found := _ask(program, workspace, asked)) is not None:
        return found
    with ThreadPoolExecutor(8) as pool:
        single = pool.map(lambda one: _ask(program, workspace, [one]), asked)
    return [answer[0] if answer else otherwise for answer in single]


def holds(workspace: Path, names: Sequence[str] = NAMES) -> list[bool]:
    """Which checks of the modules ``names`` hold for the package in ``workspace``."""
    asked = [(name, check) for name in names for check in CHECKS[name]]
    return [bool(found) for found in _each(_CHECK, workspace, asked, False)]


def answers(workspace: Path, asked: Sequence[tuple[str, str]]) -> list[str]:
    """What each expression gives, or how it fails."""
    return [str(found) for found in _each(_ANSWER, workspace, asked, "no answer")]


def right(name: str) -> str:
    return (HERE / f"{name}.py").read_text(encoding="utf-8")


def spec(name: str) -> str:
    return (HERE / f"{name}.md").read_text(encoding="utf-8")


def with_bug(name: str, bugs: Sequence[tuple[str, str]]) -> str:
    text = right(name)
    for good, bad in bugs:
        if text.count(good) != 1:
            raise ValueError(f"{name}: `{good}` is not there once")
        text = text.replace(good, bad)
    return text


def planted() -> dict[str, str]:
    return {name: with_bug(name, BUGS[name][:PLANTED]) for name in NAMES}


def write_package(workspace: Path, sources: Mapping[str, str]) -> None:
    files = {f"{PACKAGE}/{name}.py": text for name, text in sources.items()}
    write_files(workspace, {f"{PACKAGE}/__init__.py": "", **files})


def build(workspace: Path, names: Sequence[str], sources: Mapping[str, str]) -> None:
    """The specifications of ``names``, and the code of ``sources``."""
    readme = (
        "# quay\n\nWhat a harbor office computes. Each module of `quay/` is specified in the file "
        "of `specs/` with its name. Only the standard library of Python is there.\n"
    )
    write_files(workspace, {"README.md": readme, **{f"specs/{n}.md": spec(n) for n in names}})
    write_package(workspace, sources)


def check_built(names: Sequence[str]) -> Callable[[Outcome], Score]:
    """The share of the checks that hold."""

    def check(outcome: Outcome) -> Score:
        found = holds(outcome.workspace, names)
        return Score(sum(found) / len(found), "", {"right": sum(found)})

    return check


def _planted_fail() -> list[bool]:
    """Which checks the planted bugs break."""
    with tempfile.TemporaryDirectory() as folder:
        write_package(Path(folder), planted())
        return [not found for found in holds(Path(folder))]


def check_fixed(outcome: Outcome) -> Score:
    """The share of the broken checks that hold again, less those that broke on the way."""
    broken = _planted_fail()
    now = holds(outcome.workspace)
    fixed = sum(ok and was for ok, was in zip(now, broken, strict=True))
    broke = sum(not ok and not was for ok, was in zip(now, broken, strict=True))
    value = max(0.0, (fixed - broke) / sum(broken))
    return Score(value, "", {"fixed": fixed, "broke": broke})


def check_review(outcome: Outcome) -> Score:
    """Which planted bugs the calls of the answer show, each asked of code with that bug alone."""
    given = pairs(read_json(outcome.workspace / "bugs.json"), "module", "call")
    if given is None:
        return Score(0.0, "bugs.json is missing or has another form")
    calls = {
        (name.removesuffix(".py").rsplit("/", 1)[-1].rsplit(".", 1)[-1], call)
        for name, call in given
    }
    asked = sorted((name, call) for name, call in calls if name in NAMES)[:200]
    with tempfile.TemporaryDirectory() as folder:
        good = Path(folder) / "good"
        write_package(good, {name: right(name) for name in NAMES})
        wanted = answers(good, asked)
        shown: set[tuple[str, int]] = set()
        shows = [False] * len(asked)
        for at in range(PLANTED):
            bad = Path(folder) / f"bad{at}"
            write_package(bad, {name: with_bug(name, [BUGS[name][at]]) for name in NAMES})
            for number, found in enumerate(answers(bad, asked)):
                if found != wanted[number]:
                    shown.add((asked[number][0], at))
                    shows[number] = True
    false_alarms = len(calls) - sum(shows)
    bugs = PLANTED * len(NAMES)
    counts = {"found": len(shown), "missed": bugs - len(shown), "false_alarms": false_alarms}
    return Score(2 * len(shown) / (len(shown) + false_alarms + bugs), "", counts)


# Which tests of a model fail or can't run, by name.
_TESTS = """
import json, sys, unittest
sys.path.insert(0, ".")
result = unittest.TestResult()
loader = unittest.TestLoader()
def each(suite):
    for test in suite:
        if isinstance(test, unittest.TestSuite):
            yield from each(test)
        else:
            yield test
suite = loader.discover("tests")
names = [str(test) for test in each(suite)]
suite.run(result)
bad = {str(getattr(t, "test_case", t)) for t, _ in result.failures + result.errors}
json.dump([names, sorted(bad)], open(sys.argv[1], "w"))
"""


def _failing(tests: Path, sources: Mapping[str, str]) -> tuple[set[str], set[str]] | None:
    """The tests that ran with these modules, and those that failed. None when it never ended."""
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder) / "work"
        write_package(work, sources)
        shutil.copytree(tests, work / "tests")
        answer = Path(folder) / "answer.json"
        try:
            subprocess.run(
                [sys.executable, "-I", "-S", "-B", "-c", _TESTS, str(answer)],
                capture_output=True,
                timeout=60,
                check=False,
                cwd=work,
                env=NO_ENV,
            )
            ran, failed = json.loads(answer.read_text(encoding="utf-8"))
        except (OSError, ValueError, subprocess.TimeoutExpired):
            return None
    return set(ran), set(failed)


def check_tests(names: Sequence[str]) -> Callable[[Outcome], Score]:
    """The share of the bugs that make a test fail which passes without them."""

    def check(outcome: Outcome) -> Score:
        tests = outcome.workspace / "tests"
        good = {name: right(name) for name in names}
        first = _failing(tests, good) if tests.is_dir() else None
        if first is None or not first[0]:
            return Score(0.0, "there are no tests that run")

        def is_found(bug: tuple[str, tuple[str, str]]) -> bool:
            name, change = bug
            after = _failing(tests, good | {name: with_bug(name, [change])})
            return after is None or bool(after[1] - first[1])

        bugs = [(name, bug) for name in names for bug in BUGS[name]]
        with ThreadPoolExecutor(4) as pool:
            found = sum(pool.map(is_found, bugs))
        counts = {"found": found, "tests": len(first[0]), "wrong_tests": len(first[1])}
        return Score(found / len(bugs), "", counts)

    return check


def built(names: Sequence[str]) -> Callable[[Path], None]:
    """A workspace with the specifications of ``names`` and the right code."""
    return lambda workspace: build(workspace, names, {name: right(name) for name in names})


def unbuilt(names: Sequence[str]) -> Callable[[Path], None]:
    """A workspace with the specifications of ``names`` and no code."""
    return lambda workspace: build(workspace, names, {})


def build_buggy(workspace: Path) -> None:
    build(workspace, NAMES, planted())
