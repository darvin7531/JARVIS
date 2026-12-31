"""Bounded, local transformations of a single input string."""
from decimal import Context, Decimal, localcontext
from fractions import Fraction
import json
import operator
import re


ACTIONS = {
    'calc': 'Вычислить выражение: целые и десятичные числа, + - * / и скобки.',
    'units': 'Перевести длину, массу, время или температуру: «2 км в м», «32 °F to °C».',
    'sort': 'Отсортировать строки без учёта регистра.',
    'dedupe': 'Удалить повторяющиеся строки, сохранив первое вхождение.',
    'stats': 'Посчитать строки, слова и символы с пробелами.',
    'json': 'Отформатировать JSON с отступом в два пробела.',
}

_NUMBER = r'(?:[0-9]+(?:[.,][0-9]+)?|[.,][0-9]+)'
_OPS = {'+': (1, operator.add), '-': (1, operator.sub),
        '*': (2, operator.mul), '/': (2, operator.truediv)}


def _calc(text):
    tokens = re.findall(_NUMBER + r'|\S', text)
    tokens.reverse()

    def expression(priority=0, depth=0):
        if depth > 32 or not tokens:
            raise ValueError
        token = tokens.pop()
        if token == '(':
            value = expression(0, depth + 1)
            if not tokens or tokens.pop() != ')':
                raise ValueError
        elif token in ('+', '-'):
            value = expression(3, depth + 1)
            if token == '-':
                value = -value
        elif re.fullmatch(_NUMBER, token):
            value = Fraction(token.replace(',', '.'))
        else:
            raise ValueError
        while tokens and tokens[-1] in _OPS:
            level, op = _OPS[tokens[-1]]
            if level < priority:
                break
            tokens.pop()
            value = op(value, expression(level + 1, depth + 1))
        return value

    result = expression()
    if tokens:
        raise ValueError
    return result


def _format(value):
    if value.denominator == 1:
        return str(value.numerator)
    with localcontext(Context(prec=max(28, len(str(abs(value.numerator))) + 12))):
        return format(Decimal(value.numerator) / value.denominator, 'f').rstrip('0').rstrip('.')


# Base value = (input - offset) * scale.
_UNITS = {
    'length': {'мм mm': '0.001', 'см cm': '0.01', 'м m': 1, 'км km': 1000,
               'дюйм in': '0.0254', 'фут ft': '0.3048', 'миля mi': '1609.344'},
    'mass': {'мг mg': '0.001', 'г g': 1, 'кг kg': 1000, 'т t': 1000000, 'фунт lb': '453.59237'},
    'time': {'мс ms': '0.001', 'с сек s sec': 1, 'мин min': 60, 'ч h hr': 3600, 'д сут d': 86400},
    'temperature': {'°с °c c': 1, '°ф °f ф f': '5/9', 'к k': 1},
}
_OFFSETS = {'°ф °f ф f': 32, 'к k': '273.15'}


def _unit(name):
    key = '°с' if name == 'С' else name.lower()
    for kind, group in _UNITS.items():
        for aliases, scale in group.items():
            if key in aliases.split():
                return kind, Fraction(scale), Fraction(_OFFSETS.get(aliases, 0))
    raise ValueError


def _convert(text):
    match = re.fullmatch(rf'([+-]?{_NUMBER})\s*(°?\w+)\s+(?:в|to)\s+(°?\w+)', text.strip(), re.I)
    if not match:
        raise ValueError
    number, source, target = match.groups()
    kind, scale, offset = _unit(source)
    other, factor, shift = _unit(target)
    if kind != other:
        raise ValueError
    value = (Fraction(number.replace(',', '.')) - offset) * scale / factor + shift
    return f'{_format(value)} {target}'


def _unique_keys(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError
    return obj


def _pretty(text):
    obj = json.loads(text, object_pairs_hook=_unique_keys)
    encoder = json.JSONEncoder(indent=2, ensure_ascii=False, allow_nan=False)
    parts = []
    size = 0
    for part in encoder.iterencode(obj):
        size += len(part.encode())
        if size > 65536:
            raise ValueError
        parts.append(part)
    return ''.join(parts)


def run(action: str, text: str) -> str:
    try:
        if type(action) is not str or action not in ACTIONS or type(text) is not str:
            raise ValueError
        limit = 512 if action in ('calc', 'units') else 32768
        if len(text) > limit or len(text.encode()) > limit or not text.strip():
            raise ValueError
        if action == 'calc':
            return _format(_calc(text))
        if action == 'units':
            return _convert(text)
        if action == 'json':
            return _pretty(text)
        lines = text.splitlines()
        if action == 'sort':
            return '\n'.join(sorted(lines, key=str.casefold))
        if action == 'dedupe':
            return '\n'.join(dict.fromkeys(lines))
        return f'Строк: {len(lines)}, слов: {len(text.split())}, символов: {len(text)}'
    except (ValueError, ArithmeticError, RecursionError):
        raise ValueError('invalid_request') from None
