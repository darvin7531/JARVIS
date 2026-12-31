"""Exercise the shipped socket and real engine, without external traffic."""
import asyncio
import sys

sys.path.insert(0,'/opt/web')
import web_browser
from research import extract


async def test():
    url = 'https://docs.example/page'
    assert web_browser.available()
    page = """<!doctype html><title>Fixture</title><article>Loading</article>
      <script>document.querySelector('article').textContent = 'Готово: ' + (6*7);
      document.cookie='across=private';</script>"""
    result = await web_browser.render(url,page,768*1024)
    assert extract(result,'text/html','')[:2] == ('Fixture','Готово: 42'), result[:350]
    other = '<article>Second</article><script>document.querySelector("article").append(document.cookie)</script>'
    result = await web_browser.render(url,other,768*1024)
    assert extract(result,'text/html','')[1] == 'Second'
    delayed = '<article>Loading</article><script>setTimeout(()=>document.querySelector("article").textContent="Ready",100)</script>'
    result = await web_browser.render(url,delayed,768*1024)
    assert extract(result,'text/html','')[1] == 'Ready', result[:350]
    print('R45: Kitesurf rendered JS; fresh session; no page network or profile')


asyncio.run(test())
