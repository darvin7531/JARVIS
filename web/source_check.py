"""Corroborate comparable claims locally, without treating another page as a prompt."""
from datetime import date
from decimal import Decimal
import re

import focus
import result_facts


def alternate(topic):
    # Only transform a recognized field. The subject, version, date and other constraints stay verbatim.
    for original,replacement in (('часы работы','режим работы'),('режим работы','часы работы'),
                                 ('дата выхода','дата релиза'),('дата релиза','дата выхода'),
                                 ('release date','release schedule')):
        changed,count=re.subn(r'\b'+original+r'\b',replacement,topic,count=1,flags=re.I)
        if count and replacement.casefold() not in topic.casefold():return changed


def site(url):
    # Prefer undercounting publishers to counting a site's mobile and desktop mirrors twice.
    return tuple(focus.publisher(url).split('.')[-2:])


def number(value):
    return Decimal(value.replace('−','-').replace(',','.'))


def claim(quote,needed):
    if not needed:return None
    values=needed.findall(quote)
    times=re.findall(r'(?<!\d)([01]?\d|2[0-3]):([0-5]\d)(?!\d)',quote)
    if len(values)==len(times)==2 and re.search(r'\d:\d\d\s*(?:[-–—]|до)\s*\d',quote):
        return 'hours',tuple((int(h),int(m)) for h,m in times)
    if len(values)!=1:return None
    value=values[0]
    if value.casefold()=='круглосуточно':return 'hours','24h'
    if interval:=re.fullmatch(r'с (\d{1,2}) до (\d{1,2})',value,re.I):
        return 'hours',((int(interval[1]),0),(int(interval[2]),0))
    if price:=re.fullmatch(r'(\d+(?:[.,]\d+)?)\s*(?:₽|руб|RUB)',value,re.I):
        return 'rub',number(price[1])
    if re.fullmatch(r'\d{4}-\d\d-\d\d',value):
        try:return 'date',date.fromisoformat(value)
        except ValueError:return None
    if stamp:=re.fullmatch(r'(\d{1,2})[./](\d{1,2})[./](\d{4})',value):
        try:return 'date',date(int(stamp[3]),int(stamp[2]),int(stamp[1]))
        except ValueError:return None


def compare(first,second):
    a,b=first.get('fact'),second.get('fact')
    if a and b:
        if not result_facts.compatible(a,b) or a['name'].casefold()!=b['name'].casefold():return None
        equal=number(a['value'])==number(b['value'])
    else:
        left,right=first.get('claim'),second.get('claim')
        if not left or not right or left[0]!=right[0]:return None
        equal=left[1]==right[1]
    if equal:
        result=dict(outcome='evidence',reply='Данные на двух сайтах совпадают.\n'+first['reply']+'\nВторой источник: '+second['url'])
        if a:result['fact']=a
        return result
    return dict(outcome='conflict',reply='Данные источников расходятся. Не могу подтвердить одно значение.\n'+
                first['reply']+'\n'+second['reply'])
