"""Saved owner turns only: local interests through the isolated R30 gateway."""
import json
from panel_nav import settings
from playwright.sync_api import expect


def exercise(page,ok,post,origin):
    provider = ok('provider')
    destination = dict(kind=provider['kind'],base_url=provider['base_url'],model=provider['models']['t2'])
    chats = []

    def send(text,temporary=False):
        data = {'class':'public','tier':'t2','text':text,'destination':destination}
        if not temporary:
            data['session'] = dict(id=None,revision=0,context=False)
        response = post('chat',**data)
        frames = [json.loads(line) for line in response.text().splitlines()]
        assert response.ok and 'ok' in frames[-1],frames[-1]
        assert ''.join(frame.get('delta','') for frame in frames)=='Принято.'
        if not temporary:
            chat = frames[-1]['ok']['session']
            chats.append(dict(id=chat['id'],revision=chat['revision']))

    def profile():
        return ok('watch.interests')

    def learn(enabled):
        result = ok('watch.learn',enabled=enabled,revision=profile()['revision'])
        assert result==profile() and result['enabled'] is enabled and not result['items']

    assert not profile()['enabled']
    rules = ok('watch.list')
    usage = ok('ctl.summary')['usage']
    try:
        send('Меня интересует история')
        learn(True)
        initial = profile()
        send('Меня интересует музыка',temporary=True)
        send('Меня интересует пароль Лимон')
        send('Меня интересует вложение\nСодержимое файла')
        assert profile()==initial
        send('Atlas Atlas: что изменилось?')
        assert not profile()['items']
        send('Atlas уже доступен?')
        repeated = profile()
        item, = repeated['items']
        assert set(item)=={'id','topic','reason','priority','updated'}
        assert item['topic']=='Atlas' and item['priority']=='normal' and 'повтор' in item['reason'].lower()
        assert type(item['updated']) is int and item['updated']>0
        ok('session.delete',**chats.pop())
        assert not profile()['items'] and profile()['revision']>repeated['revision']
        send('Меня интересует робототехника. Не копируй этот хвост.')
        current = profile()
        goal, = current['items']
        assert goal['topic']=='робототехника' and 'хвост' not in str(current) and goal['reason']!=item['reason']
        key = dict(id=goal['id'],revision=current['revision'])
        edit = dict(**key,topic='Лунные роботы',priority='high')
        for patch in (dict(priority='urgent'),dict(topic='пароль Лимон'),dict(topic=' '),
                      dict(prompt='лишнее'),dict(revision=True),dict(revision=repeated['revision'])):
            assert not post('watch.rename',**(edit|patch)).ok
        assert profile()==current
        changed = ok('watch.rename',**edit)
        renamed, = changed['items']
        assert changed==profile() and renamed['topic']==edit['topic'] and renamed['priority']=='high'
        page.goto(origin)
        page.wait_for_selector('#draft')
        settings(page)
        page.click('#watch-open')
        panel=page.locator('#watch-interests')
        panel.locator('summary').click()
        draft=panel.get_by_role('button',name='В черновик цели')
        expect(draft).to_be_enabled()
        page.screenshot(path='target/r37-topic.png')
        draft.click()
        expect(page.locator('#watch-goal')).to_have_value(edit['topic'])
        expect(page.locator('#watch-priority')).to_have_value('high')
        expect(page.locator('#watch-url')).to_have_value('')
        expect(page.locator('#watch-consent')).not_to_be_checked()
        expect(page.locator('#watch-analysis')).not_to_be_checked()
        assert ok('watch.list')==rules
        page.goto('about:blank')
        assert not post('watch.forget',**key).ok and profile()==changed
        removed = ok('watch.forget',id=goal['id'],revision=changed['revision'])
        assert removed==profile() and not removed['items']
        send('Меня интересует космос')
        assert profile()['items']
        learn(False)
        learn(True)
        send('Atlas вышел?')
        assert not profile()['items'] and ok('watch.list')==rules
        after = ok('ctl.summary')['usage']
        assert after['tool']==usage['tool']
        assert after['inference']['used']-usage['inference']['used']==9*23
    finally:
        if profile()['enabled']:
            learn(False)
        for chat in chats:
            ok('session.delete',**chat)
    print('R37: local interests, consent, repeat, source deletion, edit, forget and reset OK')
