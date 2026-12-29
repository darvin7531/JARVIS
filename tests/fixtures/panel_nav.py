"""Use the same settings entry point on desktop and phone."""


def settings(page, section=None):
    if page.viewport_size['width'] <= 800:
        page.click('header .menu')
    page.click('#settings')
    page.wait_for_selector('#preferences[open]')
    if section:
        page.click(f'#preferences [data-page={section}]')
        page.wait_for_selector('#content:not([aria-busy])')
