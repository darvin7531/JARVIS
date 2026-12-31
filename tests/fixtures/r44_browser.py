"""One-off context review must not turn direct send into standing disclosure."""
from panel_nav import settings
from playwright.sync_api import expect


def exercise(page, ok, post, origin):
    original = ok('provider')
    fields = {k:original[k] for k in ('kind', 'base_url', 'models', 'allow_public', 'limit', 'max_output')}
    desktop = page.viewport_size
    draft, send = page.locator('#draft'), page.locator('#send')
    context = page.locator('#chat-context')
    dialog = page.locator('#cloud-confirm')
    preview = dialog.locator('pre.review').first
    add = dialog.locator('.memory-preview button').first
    submit = dialog.locator('#chat-public')
    text = 'Продолжим работу с Godot'
    first, other = ok('watch.context', text=text)
    assert all(set(note) == {'chat', 'topic', 'summary'} for note in (first, other))
    combined = text + '\n\n' + first['summary']
    reads, attempts = [], []
    history = True

    def intercept(route):
        body = route.request.post_data_json
        if body['op'] == 'watch.focus' and not history:
            return route.fulfill(json={'ok':dict(route.fetch().json()['ok'], history=False)})
        if body['op'] in ('chat', 'agent.chat', 'jobs.cloud'):
            attempts.append(body)
            # Exercise the stale consent UI without dispatch, storage or changing the source chats.
            return route.fulfill(status=409, json={'error':'stale_review'})
        if body['op'] == 'watch.context':
            reads.append(body['data'])
        route.continue_()

    def refocus_with_history(enabled):
        # Another tab changed consent. Wait for this tab to apply the refreshed policy.
        nonlocal history
        history = enabled
        with page.expect_response(lambda r:r.url==origin+'/api' and r.request.post_data_json['op']=='watch.focus'):
            page.evaluate("window.dispatchEvent(new Event('focus'))")
        expect(context).to_be_visible(visible=enabled)

    page.route(origin+'/api', intercept)
    try:
        expect(send).to_be_enabled()
        ok('save_provider', **fields, direct_send=True)
        page.goto(origin)
        expect(context).to_be_visible()
        draft.fill('Метеорология')
        context.click()
        expect(page.locator('#toast')).to_contain_text('ничего не найдено')
        expect(draft).to_have_value('Метеорология')
        assert reads == [dict(text='Метеорология')] and not attempts
        reads.clear()
        page.click('#session-new')
        expect(page.locator('#title')).to_have_text('Новый чат')
        settings(page)
        page.check('#session-temporary')
        page.click('#settings-close')
        expect(context).to_be_hidden()
        draft.fill('What do you know about me?')
        draft.press('Enter')
        expect(page.locator('#toast')).to_contain_text('временном чате')
        assert not attempts and not reads
        page.click('#session-new')
        expect(context).to_be_visible()
        for question in ('What do you know about me?', 'What are my preferences?', 'What are my projects?',
                         'Напомни мои цели', 'Мои цели', 'Что мы решили по Atlas?', 'What did we decide about Atlas?',
                         'Что дальше по Atlas?', 'Какой следующий шаг по Atlas?', 'Что у меня дальше?',
                         'What’s next for Atlas?', 'Что у меня в работе?', 'Мои интересы', 'What are my interests?',
                         'Что ты помнишь обо мне?', 'Where did we leave off?'):
            draft.fill(question)
            draft.press('Enter')
            expect(draft).to_have_value('')
            expect(send).to_be_enabled()
            assert reads == [dict(text=question)] and not attempts
            reads.clear()
        question = 'Пожалуйста, какие  у меня проекты?'
        draft.fill(question)
        context.click()
        expect(draft).to_have_value('')
        assert page.locator('.mine').last.text_content() == question
        sources = page.locator('.reply').last.locator('.memory-source')
        expect(sources).to_have_count(1)
        expect(sources).to_contain_text('Разрабатываю игру на Godot')
        assert reads == [dict(text='какие у меня проекты?')] and not attempts
        reads.clear()
        translation = 'Переведи на русский: «Stop tracking Atlas»'
        for task in ('Что дальше?', translation):
            draft.fill(task)
            draft.press('Enter')
            expect(send).to_be_enabled()
            generic, = attempts
            assert generic['data']['text'] == task and generic['data']['direct_send']
            attempts.clear()

        question = 'Напомни, какие у меня проекты?'
        draft.fill(question)
        draft.press('Enter')
        expect(send).to_be_enabled()
        assert not attempts, [(a['op'], a['data']['text']) for a in attempts]
        expect(page.locator('.mine').last).to_have_text(question)
        expect(sources).to_contain_text('Разрабатываю игру на Godot')
        for refusal in ('Больше не следи за Atlas и Boreal', 'Atlas и Boreal мне больше не интересны',
                        'Atlas and Boreal no longer interest me'):
            draft.fill(refusal)
            draft.press('Enter')
            expect(page.locator('#send:enabled, #cloud-confirm[open]').first).to_be_visible()
            assert not attempts, [(a['op'], a['data']['text']) for a in attempts]
            expect(preview).to_have_text(refusal)
            expect(submit).to_be_enabled()
            page.keyboard.press('Escape')
            expect(draft).to_have_value(refusal)

        # A second tab restores confirmation while this composer still advertises direct send.
        ok('save_provider', **fields, direct_send=False)
        draft.fill(translation)
        draft.press('Enter')
        expect(preview).to_have_text(translation)
        expect(submit).to_be_enabled()
        expect(dialog.locator('.memory-preview')).to_have_count(0)
        refocus_with_history(False)
        expect(dialog).to_be_visible()
        expect(preview).to_have_text(translation)
        expect(submit).to_be_enabled()
        page.keyboard.press('Escape')
        assert not attempts
        history = True
        ok('save_provider', **fields, direct_send=True)

        # Return to a saved conversation, not the scratch thread of local answers.
        page.set_viewport_size(dict(width=390, height=844))
        page.goto(origin)
        draft.fill(text)
        expect(context).to_be_in_viewport(ratio=1)
        page.screenshot(path='target/r44-composer-mobile.png')
        context.click()
        expect(preview).to_have_text(text)
        expect(submit).to_be_enabled()
        expect(add).to_have_attribute('aria-pressed', 'false')
        add.click()
        expect(preview).to_have_text(combined)
        assert preview.evaluate('p => p.scrollHeight <= p.clientHeight + 1')
        expect(add).to_have_text('Убрать')
        expect(submit).to_be_enabled()
        expect(submit).to_be_in_viewport(ratio=1)
        expect(add).to_be_in_viewport(ratio=1)
        assert dialog.evaluate('d => d.scrollWidth <= d.clientWidth')
        page.screenshot(path='target/r44-context-mobile.png')
        add.click()
        expect(preview).to_have_text(text)
        expect(submit).to_be_enabled()
        add.click()
        expect(submit).to_be_enabled()
        page.keyboard.press('Escape')
        expect(draft).to_have_value(text)
        assert not attempts

        # The regular shortcut remains direct even after cancelling a selection.
        draft.press('Enter')
        expect(send).to_be_enabled()
        expect(dialog).to_be_hidden()
        plain, = attempts
        assert plain['data']['direct_send'] and plain['data']['text'] == text and 'recall' not in plain['data']
        attempts.clear()
        for chosen in ([first], [other, first], []):
            expect(draft).to_have_value(text)
            context.click()
            expect(preview).to_have_text(text)
            if not chosen:
                expect(submit).to_be_enabled()
                add.click()
                expect(add).to_have_attribute('aria-pressed', 'true')
                add.click()
            for note in chosen:
                expect(submit).to_be_enabled()
                dialog.locator('.memory-preview .row').filter(has_text=note['summary']).locator('button').click()
            public = '\n\n'.join([text] + [n['summary'] for n in chosen])
            assert preview.text_content() == public
            submit.click()
            expect(send).to_be_enabled()
            reviewed, = attempts
            data = reviewed['data']
            assert reviewed['op'] == 'jobs.cloud' and data['text'] == public and 'direct_send' not in data
            expect(draft).to_have_value(text)
            expect(page.locator('.thread .failure').last).to_contain_text('устарело')
            expect(page.locator('.mine').last).to_have_text(text)
            if chosen:
                expect(page.locator('.reply').last.locator('.memory-links')).to_have_count(0)
                assert data['recall'] == dict(text=text, notes=chosen)
            else:
                assert 'recall' not in data
            attempts.clear()

        context.click()
        expect(submit).to_be_enabled()
        add.click()
        expect(preview).to_have_text(combined)
        expect(submit).to_be_enabled()
        refocus_with_history(False)
        expect(dialog).to_be_hidden()
        expect(send).to_be_enabled()
        expect(draft).to_have_value(text)
        assert not attempts

        refocus_with_history(True)
        history = False
        with page.expect_response(lambda r:r.url==origin+'/api' and r.request.post_data_json['op']=='watch.focus'):
            settings(page)
            page.click('#settings-close')
        expect(context).to_be_hidden()
        assert ok('provider')['direct_send']
    finally:
        page.unroute(origin+'/api', intercept)
        page.set_viewport_size(desktop)
        ok('save_provider', **fields, direct_send=original['direct_send'])
        assert ok('provider') == original
