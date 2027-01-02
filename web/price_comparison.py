"""Local comparisons use unrounded ruble samples, never text extracted from a reply."""
from fractions import Fraction
import re


REQUEST = re.compile(r'(?:а )?(?:что (?:из (?:них|этого) )?(?:выгоднее|дешевле)|'
                     r'какой вариант (?:выгоднее|дешевле)|сравни(?: их| оба варианта| цены| стоимость)?|'
                     r'(?:покажи |напомни )?(первый|второй)(?: вариант)?)'
                     r'(?: (?:за|на) (?:1 )?(?:гигабайт|гб|gb))?',re.I)


def compare(samples,request):
    if len(samples)!=2:
        return 'Нужны две сопоставимые цены. Уточните товар и объёмы в ГБ.'
    costs=[]
    rates=[]
    lines=[]
    for gb,total,count,seq,*_ in samples:
        cost=Fraction(total,count)
        rate=cost/gb
        costs.append(cost);rates.append(rate)
        source='одно предложение' if count==1 else f'среднее по {count} предложениям'
        line=f'{gb} ГБ: {float(cost):.2f} ₽ · {float(rate):.2f} ₽/ГБ'.replace('.',',')
        reference=f'№{seq}' if type(seq) is int else f'№{seq[1]} в предыдущей части'
        lines.append(f'{line} ({source}, см. сообщение {reference})')
    if request[1]:return lines[int(request[1].casefold()=='второй')]
    for values,metric,verdict in ((costs,'Цена','Дешевле целиком'),(rates,'Цена за гигабайт','Выгоднее за гигабайт')):
        if values[0]==values[1]:lines.append(metric+' одинаковая.')
        else:lines.append(f'{verdict}: {samples[values.index(min(values))][0]} ГБ.')
    return '\n'.join(lines)
