"""Exercise the saved cloud-send preference through the owner UI."""
from playwright.sync_api import expect
from panel_nav import settings
import r35_route


def exercise(page,ok,post,draft,usage,restart,origin,hello,greeting,goal):
    settings(page,'models')
    ask=page.locator('#confirm-cloud')
    expect(ask).to_be_checked()
    provider=ok('provider')
    fields={k:provider[k] for k in ('kind','base_url','models','allow_public','limit','max_output')}
    for patch in (dict(direct_send=1),dict(direct_send=True,allow_public=False)):
        assert not post('save_provider',**(fields|patch)).ok
    ask.uncheck()
    page.fill('#t2','changed')
    expect(ask).to_be_checked()
    page.fill('#t2',fields['models']['t2'])
    ask.uncheck()
    page.locator('#save').scroll_into_view_if_needed()
    page.screenshot(path='target/r36-settings.png')
    page.set_viewport_size(dict(width=390,height=844))
    page.locator('#save').scroll_into_view_if_needed()
    page.screenshot(path='target/r36-mobile.png')
    page.click('#save')
    page.wait_for_selector('#draft')
    page.goto('about:blank')
    restart()
    assert ok('provider')['direct_send']
    page.goto(origin)
    page.wait_for_selector('#draft')
    page.evaluate("""() => {
      window.prompts=0;
      document.addEventListener('beforetoggle',e=>{if(e.target.id==='cloud-confirm')window.prompts++},true);
    }""")
    page.fill('#draft',r35_route.SHORT)
    page.press('#draft','Enter')
    reply=page.locator('.thread .reply .bubble').last
    expect(reply).to_have_text(r35_route.ANSWER,timeout=30000)
    usage(14,11)
    page.set_viewport_size(dict(width=1360,height=920))
    settings(page)
    page.check('#text-only')
    page.click('#settings-close')
    page.fill('#draft',hello)
    page.click('#send')
    expect(reply).to_have_text(greeting,timeout=20000)
    # The last text delta can arrive before the gateway settles usage.
    expect(page.locator('#send')).to_be_enabled()
    usage(15,11)
    policy=ok('autonomy.get')
    ok('autonomy.save',mode='standard',revision=policy['revision'],current=policy['current'],
       limit=2,specialists=False,reads=[],replan=False)
    settings(page)
    page.uncheck('#text-only')
    page.click('#settings-close')
    page.fill('#draft',goal)
    page.press('#draft','Enter')
    page.wait_for_selector('#agent-result')
    expect(page.locator('#agent-public')).not_to_be_checked()
    expect(page.locator('#cloud-confirm')).to_have_count(0)
    assert page.evaluate('window.prompts')==0
    usage(16,12)
    ok('agent.cancel',id=ok('agent.status')['id'])
    page.reload()
    page.wait_for_selector('#draft')
    settings(page)
    page.click('#agent-tools')
    page.check('#use-start')
    page.click('#apply-tools')
    expect(page.locator('#agent-tools')).to_contain_text('· 1')
    page.click('#settings-close')
    page.fill('#draft',hello)
    page.press('#draft','Enter')
    expect(page.locator('#cloud-schemas')).to_contain_text('start')
    page.keyboard.press('Escape')
    usage(16,12)
    page.reload()
    page.wait_for_selector('#draft')
    # The owner turns prompts back on from a second tab.
    ok('save_provider',**fields,direct_send=False)
    assert post('chat',direct_send=True,tier='t2',text=hello,**{'class':'public'},
                destination=dict(kind=fields['kind'],base_url=fields['base_url'],model=fields['models']['t2'])).json()['error']=='stale_review'
    draft(hello)
    page.keyboard.press('Escape')
    usage(16,12)
    settings(page,'models')
    expect(ask).to_be_checked()
    ask.uncheck()
    page.fill('#endpoint','https://other.example/v1')
    expect(ask).to_be_checked()
    expect(ask).to_be_disabled()
    page.select_option('#kind','local')
    expect(ask).to_be_hidden()
    print('R36: prompt default, persistent direct background/text/chat, separate result consent and revocation OK')
