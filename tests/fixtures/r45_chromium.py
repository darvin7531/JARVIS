"""Hosted Chromium: one selected excerpt, one original panel document, no transport."""
import json
from pathlib import Path
import re
import shutil
from tempfile import TemporaryDirectory

from playwright.sync_api import expect, sync_playwright


ROOT = Path(__file__).resolve().parents[2]
PANEL = 'https://panel.example'
ACCOUNT = 'https://account.example'
URL = ACCOUNT + '/balance'
CARD = f'''<section data-browser-id="operation" data-browser-request="{URL}">
  <textarea id="browser-excerpt"></textarea></section>
  <script>window.inputs = []; document.oninput = e => inputs.push(e.target.value)</script>'''
PAGE = '''<title>private-title</title><p>Баланс <b>320 ₽</b></p><p>Другая строка</p>
  <input value="private-input"><textarea>private-field</textarea>
  <select><option>private-option</option></select><div contenteditable>private-edit</div>
  <p hidden>private-hidden</p><p style="visibility:hidden">private-css</p>
  <div style="height:0;overflow:hidden"><span>private-clipped</span></div>
  <div style="opacity:0"><p>private-opacity</p></div><details><p>private-closed</p></details>
  <a href="/private-link?key=private-query">https://account.example/private</a>
  <p>https://account.example/path?key=private-url</p><p>?key=private-param</p>
  <iframe srcdoc="private-frame"></iframe>'''


def exercise(context, manifest):
    unexpected = []

    def serve(route):
        request = route.request
        if request.method == 'GET' and request.is_navigation_request():
            if request.url in (PANEL+'/', ACCOUNT+'/fake'):
                return route.fulfill(content_type='text/html; charset=utf-8', body=CARD)
            if request.url == URL:
                return route.fulfill(content_type='text/html; charset=utf-8', body=PAGE,
                                     headers={'X-Test':'private-header'})
        unexpected.append(request.url)
        route.abort()

    context.route(re.compile('^https?://'), serve)
    popup = context.pages[0]
    popup.goto('chrome://extensions/')
    item = popup.locator('extensions-item').filter(has_text=manifest['name'])
    extension = 'chrome-extension://' + item.get_attribute('id') + '/'
    panel, account = context.new_page(), context.new_page()
    panel.goto(PANEL)
    account.goto(URL)
    account.evaluate("document.cookie='fixture=private-cookie'")
    field = panel.locator('#browser-excerpt')
    card = panel.locator('section')
    preview = popup.locator('textarea')
    action = popup.get_by_role('button', name='Вставить в JARVIS')
    status = popup.get_by_role('status')

    def open_popup(tab):
        tab.bring_to_front()
        popup.goto(extension + manifest['action']['default_popup'])
        expect(status).not_to_have_text('')

    def screenshot(tab, name):
        popup.bring_to_front()
        try:
            popup.locator('body').screenshot(path=f'target/r45-chromium-{name}.png')
        finally:
            tab.bring_to_front()

    def click(tab, button):
        assert popup.evaluate('''async () =>
          (await chrome.tabs.query({active:true, currentWindow:true}))[0].url''') == tab.url
        expect(button).to_be_enabled()
        button.evaluate('e => e.click()')

    def arm(first=False):
        open_popup(panel)
        expect(popup.locator('body')).to_contain_text(PANEL)
        expect(popup.locator('body')).to_contain_text(URL)
        if first:
            assert popup.evaluate('chrome.storage.local.get(null)') == {}
            assert popup.evaluate('chrome.storage.session.get(null)') == {}
            screenshot(panel, 'bind')
        click(panel, popup.get_by_role('button', name='Привязать и начать' if first else 'Начать'))
        expect(status).to_contain_text('Откройте')
        assert popup.evaluate('chrome.storage.local.get(null)') == {'origin':PANEL}
        assert popup.evaluate('''async () => {
          const {pending} = await chrome.storage.session.get('pending');
          return pending.documentId && pending.expires > Date.now() && pending.expires <= Date.now()+300000;
        }''')

    def select():
        open_popup(account)
        expect(popup.locator('body')).to_contain_text(PANEL)
        expect(popup.locator('body')).to_contain_text(URL)
        assert preview.input_value().split() == ['Баланс', '320', '₽', 'Другая', 'строка']
        expect(action).to_be_disabled()
        preview.evaluate("e => { e.focus(); const i=e.value.indexOf('320 ₽'); e.setSelectionRange(i,i+5) }")
        expect(action).to_be_enabled()
        assert panel.evaluate('inputs') == [] and field.input_value() == ''

    card.evaluate('e => e.hidden = true')
    open_popup(panel)
    expect(popup.get_by_role('button', name='Привязать и начать')).to_be_hidden()
    card.evaluate('e => e.hidden = false')
    for invalid in ('http://account.example/balance', URL+'?key=private', URL+'#other'):
        card.evaluate('(e,url) => e.dataset.browserRequest = url', invalid)
        open_popup(panel)
        expect(popup.locator('button')).to_be_hidden()
    card.evaluate('(e,url) => e.dataset.browserRequest = url', URL)
    arm(first=True)
    account.goto(ACCOUNT+'/fake')
    open_popup(account)
    expect(popup.locator('button')).to_be_hidden()
    expect(preview).to_be_hidden()
    account.goto(URL)
    account.evaluate("history.replaceState(null,'','?other')")
    open_popup(account)
    expect(preview).to_be_hidden()
    account.evaluate("history.replaceState(null,'','/balance')")
    select()
    screenshot(account, 'select')
    click(account, action)
    expect(field).to_have_value('320 ₽')
    assert panel.evaluate('inputs') == ['320 ₽']
    open_popup(account)
    expect(preview).to_be_hidden()
    assert popup.evaluate('chrome.storage.session.get(null)') == {}

    field.evaluate("e => e.value = ''")
    for drift in ('id', 'url', 'document', 'source', 'expiry'):
        panel.reload()
        arm()
        select()
        if drift == 'id':
            card.evaluate("e => e.dataset.browserId = 'other'")
        elif drift == 'url':
            card.evaluate("e => e.dataset.browserRequest += '/other'")
        elif drift == 'document':
            panel.reload()
        elif drift == 'source':
            account.evaluate("history.replaceState(null,'','/other')")
        else:
            popup.evaluate('''async () => {
              const {pending} = await chrome.storage.session.get('pending');
              await chrome.storage.session.set({pending:{...pending, expires:Date.now()-1}});
            }''')
        click(account, action)
        expect(status).to_contain_text('Начните заново')
        assert panel.evaluate('inputs') == [] and field.input_value() == '', drift
        account.evaluate("history.replaceState(null,'','/balance')")
    assert not unexpected, unexpected
    print('R45 Chromium: pinned panel, selected visible text, one insertion and drift refusals OK')


with TemporaryDirectory() as tmp, sync_playwright() as pw:
    source = ROOT/'web/chromium'
    assert (source/'manifest.json').is_file(), 'Missing JARVIS active-tab extension'
    manifest = json.loads((source/'manifest.json').read_text())
    assert manifest['manifest_version'] == 3
    assert sorted(manifest['permissions']) == ['activeTab', 'scripting', 'storage']
    assert not any(manifest.get(k) for k in ('host_permissions', 'optional_host_permissions',
                   'optional_permissions', 'content_scripts', 'externally_connectable', 'background'))
    # Opening the popup as a background tab cannot grant activeTab like a toolbar click.
    addon = shutil.copytree(source, Path(tmp)/'extension')
    (addon/'manifest.json').write_text(json.dumps(dict(manifest, host_permissions=[PANEL+'/*', ACCOUNT+'/*'])))
    with pw.chromium.launch_persistent_context(Path(tmp)/'profile', channel='chromium', headless=True,
            args=[f'--disable-extensions-except={addon}', f'--load-extension={addon}']) as browser:
        exercise(browser, manifest)
