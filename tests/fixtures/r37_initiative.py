"""Exercise proactive work through the isolated owner gateway."""
import r34_watch


def exercise(page,ok,post,state,restart,login,origin,usage):
    info=ok('watch.interests')
    assert info==dict(enabled=False,revision=0,items=[]),info
    assert not post('watch.learn',enabled=1,revision=0).ok
    assert not post('watch.learn',enabled=True,revision=1).ok
    policy=ok('autonomy.get')
    ok('autonomy.save',mode='independent',revision=policy['revision'],current=policy['current'],
       limit=2,specialists=False,reads=[],replan=False,background_t1=True)
    goal=dict(goal='Выбрать версию Atlas',verify='https://cloud.example/notes',
              days=30,priority='normal',digest=9,offset=180,analysis=None)
    for diff in (dict(days=0),dict(digest=24),dict(verify='http://127.0.0.1/'),dict(analysis=True)):
        assert not post('watch.add',**r34_watch.RULE,initiative=goal|diff).ok
    usage(24,12)
