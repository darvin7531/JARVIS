"""Exercise the two authenticated delivery endpoints with a real queued web turn."""
import time


def exercise(ok,post,peer,goal,answer,destination,selected,usage):
    tab = '7'*32
    def pulse(active=True):
        return ok('panel.presence',tab=tab,active=active)
    assert post('panel.presence',tab=tab,active=1).status==400
    assert post('panel.received',tab=tab,ticket='bad').json()=={'ok':False}
    assert pulse() is None
    calls = len(peer.seen)
    tools = ok('ctl.summary')['usage']['tool']['used']
    request = dict(text=goal,tier='t2',selected=selected,background=True,destination=destination,
                   revision=ok('autonomy.get')['revision'],session=dict(id=None,revision=0,context=False))
    request['class']='public'
    result=ok('jobs.cloud',**request)
    deadline=time.monotonic()+25
    while time.monotonic()<deadline:
        item=pulse()
        if item:
            break
        time.sleep(.15)
    else:
        raise AssertionError('No web preview for the active tab')
    assert answer in item['text'] and not ok('panel.received',tab='8'*32,ticket=item['ticket'])
    assert ok('panel.received',tab=tab,ticket=item['ticket'])
    assert not ok('panel.received',tab=tab,ticket=item['ticket'])
    assert pulse() is None and pulse(False) is None
    assert ok('session.open',id=result['session']['id'])['turns'][-1]['reply']==answer
    usage(calls+3,tools)
    print('R47: authenticated web turn, focused tab, single receipt and metered answer OK')
