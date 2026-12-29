"""Turn saved cross-chat evidence into unattended, scoped work."""


def exercise(page,ok,post,state,restart,login,origin):
    page.goto('about:blank')
    prefs=ok('watch.focus')
    assert prefs==dict(revision=0,history=False,endpoint='',offset=0,digest=9,analysis=None)
    assert not post('watch.focus.save',**(prefs|dict(history=True,endpoint='https://cloud.example/search'))).ok
    assert not ok('watch.interests')['enabled']
