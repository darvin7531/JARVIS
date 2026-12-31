# JARVIS

[Русский](#русский) · [English](#english)

## Русский

JARVIS — личный ассистент для собственного Linux-сервера. Задайте вопрос в веб-чате, поручите работу на потом или попросите следить за темой. Если закрыть браузер, сервер продолжит разрешённые фоновые задания. История, очередь и запросы на подтверждение останутся в панели.

**[Первый запуск](docs/R30.md) · [Сборка из исходников](docs/R16.md) · [Подключение Telegram](docs/R46.md)**

### Что можно поручить

| Задача | Как это работает |
| --- | --- |
| «Что изменилось в проекте?» | [Инструменты проекта](docs/R21.md) читают файлы и изменения Git в пределах выданных прав. [План](docs/R24.md) можно проверить до запуска. |
| «Какая версия указана на этой странице?» | [Браузер](docs/R45.md) открывает публичную страницу. Для страницы с авторизацией вы сами выбираете фрагмент в Chromium. |
| «Следи за обновлениями Godot» | Настройте [наблюдение за источником](docs/R34.md) или разрешите [подбор тем по интересам](docs/R37.md). JARVIS отделяет срочные новости от сводки и учитывает часы тишины. |
| «Сообщи, когда закончишь» | Уведомление появится в активной панели. Если вас нет, оно может прийти в привязанный личный чат Telegram. На вопросы из Telegram агент отвечает там же. |

### Начало работы

1. На доверенном сервере Linux x86-64 подготовьте Docker Engine, Compose v2 с `up --wait`, Bash и GitHub CLI. Для новой установки выберите успешную [сборку для сервера](https://github.com/darvin7531/JARVIS/actions/workflows/small-build.yml) с событием `push`. [Скачайте комплект и проверьте контрольные суммы](docs/R30.md). Если артефакт истёк, используйте [сборку из исходников](docs/R16.md).
2. Откройте панель через SSH-туннель по инструкции ниже. В приватном терминале сервера из каталога комплекта выполните `bash start.sh invite`. Введите приглашение и новый пароль в браузере.
3. В **Настройки → Модели** подключите провайдера с поддержкой инструментов. Для [чата и фоновых задач](docs/R32.md) достаточно одной облачной модели в поле **T2**. Видеокарта и [Ollama](docs/R30-ollama.md) для этого не нужны. По умолчанию лимит вызовов инструментов равен нулю.

Для управления наблюдениями из Telegram отдельно разрешите уведомления, их содержимое и изменение наблюдений. Нажмите **Ответить** на находке бота и напишите «Прочитано» или «Приостанови наблюдение». Для целей также доступны «Больше такого» и «Меньше такого». Эти команды обрабатывает сам сервер без вызова модели.

**Доступ и данные.** Не публикуйте порт `8787`. Вводите ключи и токен бота только в защищённой панели. Разрешение изучать историю локально не даёт разрешения отправлять её в облако. Проверяйте получателя и выбранные фрагменты перед передачей. Перед обновлением [сохраните данные и предыдущую версию](docs/R16.md#обслуживание-и-восстановление).

[Справочник команд и восстановления](docs/REFERENCE.md) · [Автономное ядро без веб-панели](docs/R15.md) · [Инструменты и MCP](docs/R17.md) · [Голос](docs/R16-voice.md)

## English

JARVIS is a personal assistant you host on a Linux server. Ask a question in the web chat, queue work for later, or follow a topic. The server keeps running approved background jobs after you close the browser. Reopen the panel to see your conversations, job queue and requests for approval.

**[First task](docs/R30.md) · [Build from source](docs/R16.md) · [Connect Telegram](docs/R46.md)** — the web guides and panel use Russian. The [Core reference](docs/REFERENCE.md) is in English.

### What you can ask

| Request | How it works |
| --- | --- |
| “What changed in this project?” | [Project tools](docs/R21.md) read files and Git changes within the permissions you grant. You can review a [plan](docs/R24.md) before it runs. |
| “Which version does this page list?” | The [browser](docs/R45.md) can read a public page. For a signed-in page, you select the excerpt yourself in Chromium. |
| “Watch for Godot updates.” | [Track a source](docs/R34.md) or opt in to [topics based on your interests](docs/R37.md). JARVIS separates urgent findings from digest items and respects quiet hours. |
| “Let me know when it’s done.” | The active panel gets the notification first. If you’re away, it can go to your linked private Telegram chat. Questions sent in Telegram are answered there. |

### Getting started

1. Use a trusted Linux x86-64 server with Docker Engine, Compose v2 supporting `up --wait`, Bash and GitHub CLI. For a fresh install, choose a successful **push** run of [Small server build](https://github.com/darvin7531/JARVIS/actions/workflows/small-build.yml). Confirm its commit, then use the commands below. If the artifact has expired, [build from source](docs/R16.md).
2. Open the panel through the SSH tunnel below. In a private server terminal, run `bash start.sh invite` from the package directory. Enter the invitation and a new password in your browser.
3. In **Settings → Models** (Настройки → Модели), connect a provider that supports tool calls. One cloud model in **T2** is enough for [chat and background tasks](docs/R32.md). No GPU or [Ollama](docs/R30-ollama.md) is required for this setup. The tool call limit starts at zero.

To manage watches through Telegram, enable watch alerts, their contents and the separate permission to change watches. Use **Reply** on a finding and send `Прочитано` (mark as read) or `Приостанови наблюдение` (pause this watch). For goals, `Больше такого` prioritizes similar updates and `Меньше такого` keeps them in notes without alerts. The server handles these phrases without calling a model.

**Access and data.** Keep port `8787` private. Enter API keys and the bot token only in the secured panel. Permission to learn locally from saved chats does not authorize uploading them. Check the recipient and selected excerpts before sharing. [Back up data and the previous version](docs/R16.md#обслуживание-и-восстановление) before upgrading.

[Command and recovery reference](docs/REFERENCE.md) · [Offline Core without the panel](docs/R15.md) · [Tools and MCP](docs/R17.md) · [Voice](docs/R16-voice.md)

## Установка / Installation

**Новая установка на сервере / Fresh server install** — замените `RUN_ID` номером проверенного запуска / replace `RUN_ID` with the verified run number.

```bash
set -eu
repo=darvin7531/JARVIS
run=RUN_ID
rev=$(gh run view "$run" -R "$repo" --json headSha --jq .headSha)
mkdir -p dist
mkdir "dist/$rev"
gh run download "$run" -R "$repo" -n "jarvis-web-$rev" -D "dist/$rev"
cd "dist/$rev"
sha256sum --strict -c SHA256SUMS
bash start.sh init
bash start.sh status
```

**На своём компьютере / On your computer** — замените `USER@SERVER` адресом для SSH / replace `USER@SERVER` with your SSH destination.

```bash
ssh -N -L 127.0.0.1:8787:127.0.0.1:8787 USER@SERVER
```

Откройте / Open <http://127.0.0.1:8787>.
