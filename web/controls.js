const states = {
  new: 'Новая', queued: 'В очереди', running: 'В работе', waiting_event: 'Ждёт события',
  waiting_approval: 'Ждёт решения', paused: 'Пауза', closed: 'Закрыта', cancelled: 'Отменена',
  up: 'Доступен', down: 'Недоступен', stale: 'Данные устарели', unknown: 'Нет данных',
  draft: 'Черновик', tested: 'Проверен', approved: 'Одобрен', active: 'Активен',
  revoked: 'Отозван', quarantined: 'Карантин', denied: 'Отклонено', pending: 'Ожидает решения'
};
const errors = {
  center_stale: 'Данные изменились или действие недоступно. Обновите страницу и проверьте ещё раз.',
  center_no_plan: 'Нет действующего плана для этой задачи в worker.json.',
  center_private_or_changed: 'Запрос не публичный или контракт изменился. Проверьте его в Core.',
  center_unavailable: 'Core отклонил запрос. Проверьте настройки и состояние записи.',
  invalid_arguments: 'Проверьте заполненные поля.', memory_denied: 'Проверьте имя хоста и ревизию записи.',
  offline_required: 'Для обслуживания остановите демон, исполнителей и другие клиенты.',
  backup_failed: 'Копия не создана. Проверьте место на диске и каталог panel-backup.'
};
const safe = value => String(value).replace(/[\x00-\x1f\x7f-\x9f\u061c\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff]/gu,
  c => `\\u{${c.codePointAt(0).toString(16)}}`);
const date = ms => ms ? new Date(ms).toLocaleString('ru-RU') : 'нет данных';

export async function renderControls(section, view, {api, el, toast, confirmAction}) {
  const get = (op, data = {}) => api(`ctl.${op}`, data);
  const div = (className, ...children) => el('div', {className}, ...children);
  const stack = (...items) => div('stack', ...items);
  const row = (...items) => div('row', ...items);
  const muted = text => div('muted', text);
  const pill = text => el('span', {className: 'pill'}, text);
  const heading = title => el('h3', {}, title);
  const panel = (title, ...items) => el('section', {className: 'panel stack'}, el('h2', {}, title), ...items);
  const field = (label, node) => el('label', {}, label, ' ', node);
  const input = (maxLength = 128) => el('input', {maxLength, autocomplete: 'off'});
  const pre = text => el('pre', {}, text);
  const details = (title, data) => el('details', {}, el('summary', {}, title), pre(safeJson(data)));
  const safeJson = data => JSON.stringify(data, (_, v) => typeof v === 'string' ? safe(v) : v, 2);
  const state = s => pill(Object.hasOwn(states, s) ? states[s] : safe(s));
  const page = stack();
  view.replaceChildren(page);
  let busy = false;
  function button(label, fn, className = '') {
    const node = el('button', {type: 'button', className, onclick: async () => {
      if (busy) return;
      busy = node.disabled = true;
      try { await fn(); }
      catch (err) { toast(errors[err.message] || err.message); }
      finally { busy = node.disabled = false; }
    }}, label);
    return node;
  }
  async function change(op, data, prompt, refresh, result = 'Сохранено') {
    if (prompt && !await confirmAction(prompt)) return;
    await get(op, data);
    toast(result);
    await refresh();
  }
  const planView = p => stack(pre(safe(p.goal)), muted(`${safe(p.resource)} · ${p.mode} · до ${p.steps} шагов · до ${date(p.expires * 1000)}`));

  async function tasks(offset = 0) {
    const items = await get('tasks', {offset});
    const id = input(4096), title = input(256), preview = stack();
    const add = button('Проверить план', async () => {
      const key = {id: id.value.trim(), revision: 1};
      const name = title.value.trim();
      if (!name || !key.id) return toast('Укажите ID и название задачи.');
      const plan = await get('plan', key);
      preview.replaceChildren(heading(`${safe(key.id)} · ${safe(name)}`), planView(plan),
        button('Создать задачу', () => change('create', {id: key.id, title: name, plan},
          `Создать ${safe(key.id)} без запуска?`, () => tasks(), 'Задача создана'), 'primary'));
    });
    id.oninput = title.oninput = () => preview.replaceChildren();
    const list = panel('Очередь и история', row(button('Обновить', () => tasks(offset)),
      offset ? button('Назад', () => tasks(offset - 20)) : null,
      items.length === 20 ? button('Дальше', () => tasks(offset + 20)) : null));
    if (!items.length) list.append(muted(offset ? 'Дальше записей нет.' : 'Задач пока нет. Создайте первую по плану владельца.'));
    for (const task of items) {
      const label = task.state === 'waiting_approval' && !task.proposal ? pill('Нужно закрыть') : state(task.state);
      const open = button(safe(task.title || task.id), () => openTask(task, offset), task.proposal ? 'primary' : '');
      list.append(row(open, label, muted(`${safe(task.id)} · v${task.revision}${task.max_steps ? ` · ${task.steps}/${task.max_steps} шагов` : ''}`)));
    }
    page.replaceChildren(list, panel('Создать по плану', row(field('ID из worker.json', id), field('Название без секретов', title), add), preview));
  }

  async function openTask(task, offset) {
    const {id, revision, proposal} = task, key = {id, revision};
    const {plan, progress, events, executions, proposals, evidence} = await get('detail', key);
    const back = () => tasks(offset);
    const actions = row(button('К списку', back));
    const box = panel(safe(task.title || id), row(state(task.state), muted(`${safe(id)} · v${revision}`)),
      plan ? planView(plan) : muted('Действующий план не найден.'), actions);
    if (progress.pending || progress.quarantined) box.append(muted('Исход действия не подтверждён. Перед повтором нужна сверка в Core.'));
    const act = (label, op, prompt, css, result) => actions.append(button(label, () => change(op,
      op === 'start' ? {...key, plan} : key, `${safe(id)} · v${revision}. ${prompt}`, back, result), css));
    if (task.state === 'new' && plan && !progress.quarantined) act('Запустить', 'start', 'Передать этот план исполнителю?', 'primary', 'В очереди');
    if (task.state === 'queued') act('Пауза', 'pause', 'Приостановить задачу?', '', 'Задача приостановлена');
    if (task.state === 'paused') act('Продолжить', 'resume', 'Возобновить задачу?', 'primary', 'Пауза снята');
    if (['queued', 'running', 'waiting_event', 'waiting_approval', 'paused'].includes(task.state)) {
      act('Отменить задачу', 'cancel', 'Отменить? Начатые действия не откатятся.', 'danger', 'Отменено. Проверьте незавершённые действия.');
    }
    if (task.state === 'waiting_approval' && proposal) {
      const preview = stack();
      actions.append(button('Сверить запрос', async () => {
        const review = await get('review', {...key, proposal});
        const decide = approve => change('decide', {...key, proposal, review, approve},
          `${approve ? 'Разрешить один раз' : 'Отклонить'} ${safe(review.id)} для ${safe(id)} · v${revision}?`, back,
          approve ? 'Разрешено. Задача в очереди.' : 'Отклонено. Для завершения отмените задачу.');
        preview.replaceChildren(heading(`Предложение ${safe(review.id)} · до ${date(review.expires * 1000)}`),
          planView(review.plan), muted(`Область: ${review.scopes.join(', ')} · Запреты: ${safeJson(review.denied_resources)}`),
          heading('Полный публичный запрос'), pre(review.request),
          ...(review.permitted_text ? [heading('Разрешённый текст · точное совпадение'), pre(review.permitted_text)] : []),
          row(button('Разрешить один раз', () => decide(true), 'primary'), button('Отклонить', () => decide(false), 'danger')));
      }, 'primary'));
      box.append(preview);
    }
    const history = panel('Журнал задачи', muted(`Шаги: ${progress.steps} · Ошибки: ${progress.failures}`));
    for (const [label, rows] of [['Решения', proposals], ['Исполнение', executions], ['Свидетельства', evidence]]) {
      if (rows.length) history.append(details(`${label} · ${rows.length}`, rows));
    }
    for (const event of events) history.append(details(`${date(Date.parse(event.occurred_at))} · ${event.type === 'other' ? 'Содержимое скрыто' : event.type} ${event.status || event.outcome || ''}`, event));
    page.replaceChildren(box, history);
    if (plan) {
      const question = input(4096), answer = stack();
      page.append(panel('Отдельный вопрос', muted('Только для публичной задачи. Локальная модель без инструментов расходует общий бюджет.'),
        row(field('Вопрос', question), button('Спросить', async () => {
          const reply = await get('question', {...key, plan, question: question.value});
          answer.replaceChildren(pre(reply.text), muted(reply.truncated ? 'Ответ сокращён' : 'Ответ модели'));
        })), answer));
    }
  }

  function library() {
    const name = input(), content = stack();
    const select = async register => {
      const host = name.value.trim();
      if (!host) return toast('Укажите хост.');
      if (register && !await confirmAction(`Создать область памяти ${safe(host)}? Подключения к хосту не будет.`)) return;
      const canonical = await get(register ? 'register' : 'host', {host});
      if (section === 'skills') await skills(canonical, content);
      else await memory(canonical, content);
    };
    page.append(panel('Область памяти', row(field('Хост или псевдоним', name),
      button('Открыть', () => select(false), 'primary'), button('Новый хост', () => select(true)))), content);
  }

  async function memory(host, content, query = '', after = 0) {
    const rows = await get('notes', query ? {host, query} : {host, after});
    const search = input(256), note = el('textarea', {rows: 3, maxLength: 2048});
    search.value = query;
    const refresh = () => memory(host, content);
    const list = panel(`Записи · ${host}`, row(field('Поиск по актуальным', search),
      button('Найти', () => memory(host, content, search.value.trim())), button('Все записи', refresh)));
    if (!rows.length) list.append(muted('Записей нет.'));
    for (const item of rows) {
      const key = {host, id: item.id, revision: item.revision};
      const actions = row(), editor = stack();
      if (!item.stale && !item.episode) actions.append(button('Исправить', () => {
        const edit = el('textarea', {rows: 3, value: item.text, maxLength: 2048});
        editor.replaceChildren(field('Новый текст', edit), row(button('Сохранить', () => change('note.edit',
          {...key, text: edit.value, public: true}, `Заменить публичную запись ${host} #${item.id} · v${item.revision}?`, refresh), 'primary'),
          button('Отмена', () => editor.replaceChildren())));
      }));
      actions.append(button('Удалить', () => change('note.delete', key,
        `Удалить ${host} #${item.id} и зависимые версии навыков?`, refresh, 'Запись удалена'), 'danger'));
      list.append(stack(muted(`#${item.id} · v${item.revision} · ${safe(item.source)} · ${item.stale ? 'устарела' : 'до ' + date(item.expires_at * 1000)}`),
        pre(safe(item.text)), actions, editor));
    }
    if (!query && rows.length === 32) list.append(button('Следующие записи', () => memory(host, content, '', rows.at(-1).id)));
    const profile = stack();
    content.replaceChildren(list, panel('Публичная заметка на 30 дней', field('Текст без секретов, до 2048 байт', note),
      row(button('Добавить', () => change('note.add', {host, text: note.value, public: true},
        `Записать в публичную память ${host}?`, refresh), 'primary'))), profile);
    async function loadProfile() {
      const {enabled, revision, profile: values} = await get('profile.show', {host});
      const box = panel(`Профиль · ${host}`, row(pill(enabled ? 'Включён' : 'Выключен'), button(enabled ? 'Отключить и очистить' : 'Включить',
        () => change(enabled ? 'profile.disable' : 'profile.enable', {host}, enabled ? `Очистить профиль ${host}?` : `Включить профиль ${host}?`, loadProfile), enabled ? 'danger' : '')));
      if (enabled) {
        for (const [key, label, choices] of [['language', 'Язык', {ru: 'Русский', en: 'Английский'}],
          ['detail', 'Подробность', {brief: 'Кратко', detailed: 'Подробно'}], ['tone', 'Тон', {formal: 'Деловой', casual: 'Неформальный'}]]) {
          const select = el('select', {}, el('option', {value: ''}, 'Не задано'), ...Object.entries(choices).map(([v, name]) =>
            el('option', {value: v, selected: Boolean(values[key]?.[v]?.confirmed)}, name)));
          box.append(row(field(label, select), button('Применить', () => change(select.value ? 'profile.set' : 'profile.forget',
            {host, revision, key, value: select.value}, null, loadProfile))));
        }
        const report = stack();
        box.append(row(button('Предложения и конфликты', async () => report.replaceChildren(pre(safeJson(await get('profile.consolidate', {host}))))), report));
      }
      profile.replaceChildren(box);
    }
    await loadProfile();
  }

  async function skills(host, content) {
    const {skills: entries, sandbox} = await get('skills', {host});
    const refresh = () => skills(host, content);
    const list = panel(`Навыки · ${host}`, muted(`Песочница formula-v1: ${sandbox ? 'доступна' : 'недоступна'} · без сети и файлов`),
      row(button('Обновить', refresh), button('Импорт из panel-skill.json', () => change('skill.draft', {host},
        `Создать черновик из приватного файла panel-skill.json для ${host}?`, refresh, 'Черновик добавлен'))));
    if (!entries.length) list.append(muted('Версий нет. Для импорта поместите файл навыка в рабочий каталог Core с правами 0600.'));
    for (const item of entries) {
      const key = {host, digest: item.digest}, body = stack();
      const show = async () => {
        const bundle = await get('skill.show', key);
        const manifest = bundle.manifest ? await get('skill.manifest', key) : null;
        const actions = row();
        const act = (op, label, css = '', extra = {}) => actions.append(button(label, () => change(`skill.${op}`, {...key, ...extra},
          `${label}? ${host} · ${item.name} · v${item.version}\n${item.digest}`, refresh), css));
        if (item.state === 'draft' || item.state === 'quarantined') {
          if (bundle.plugin === 'formula-v1') act('check', 'Проверить по panel-checks.json');
          else if (!item.episode) act('test', 'Проверить');
        }
        if (item.state === 'tested') act('approve', 'Одобрить', 'primary');
        if (item.state === 'approved') {
          if (manifest && !manifest.granted.length) act('grant', 'Выдать run-public для показанных проверок', 'primary', {checks_sha256: manifest.checks_sha256});
          else act('activate', 'Активировать эту версию', 'primary');
        }
        if (item.state === 'active') act('disable', 'Отключить');
        if (manifest?.granted.length) act('ungrant', 'Отозвать run-public', 'danger');
        if (item.state !== 'revoked') act('revoke', 'Отозвать навсегда', 'danger');
        else if (manifest) act('remove', 'Удалить плагин', 'danger');
        body.replaceChildren(muted(item.digest), pre(bundle['SKILL.md'].split('\n').map(safe).join('\n')), details('Полный пакет', bundle));
        if (manifest) body.append(heading('Права и проверки'), pre(safeJson(manifest)));
        body.append(actions);
        if (item.state === 'active' && manifest?.granted.length) {
          const x = input(20), output = el('output');
          body.append(row(field('Публичное целое число', x), button('Вычислить', async () => {
            output.textContent = await get('skill.run', {...key, input: x.value});
          }), output));
        }
      };
      list.append(stack(row(button(`${item.name} · v${item.version}`, show), state(item.state)), body));
    }
    const audit = panel('Журнал расширений');
    async function load(after = 0) {
      const rows = await get('audit', {host, after});
      if (!rows.length) audit.append(muted('Других событий нет.'));
      for (const entry of rows) audit.append(details(`${date(entry.at * 1000)} · ${safe(entry.event)}`, entry));
      if (rows.length === 32) audit.append(button('Дальше', async () => {
        audit.lastElementChild.remove();
        await load(rows.at(-1).id);
      }));
    }
    content.replaceChildren(list, audit);
    await load();
  }

  async function devices() {
    const id = input(32), result = stack();
    async function node(name) {
      const status = await get('node', {id: name});
      result.replaceChildren(row(heading(status.id), pill(status.revoked ? 'Отозван' : status.connected ? 'На связи' : 'Нет связи')),
        muted(`Последний ответ: ${date(status.last_seen_ms)}`), details('История узла', status.commands));
    }
    const world = panel('Наблюдения', row(button('Обновить', devices), muted('Сохранённые данные без опроса устройств.')));
    page.replaceChildren(world, panel('Реестр узлов', row(field('ID узла', id), button('Проверить статус', () => node(id.value.trim()))), result));
    try {
      const data = await get('world');
      if (!data) {
        world.append(muted('Инвентарь ещё не настроен. Добавьте world.json в рабочий каталог Core.'));
        return;
      }
      for (const e of data.entities) {
        world.append(stack(row(heading(e.id), state(e.state), muted(e.source),
          e.source === 'node' ? button('Статус узла', () => node(e.id)) : null),
          muted(`Измерение: ${date(e.observed_ms)} · TTL ${e.ttl_ms} мс${e.metric == null ? '' : ` · значение ${e.metric}`}`),
          e.depends_on.length ? muted(`Зависит от: ${e.depends_on.join(', ')}${e.cause ? ` · причина: ${e.cause}` : ''}`) : null));
      }
      if (data.events.length) world.append(details('Журнал наблюдений', data.events));
    } catch (err) {
      if (err.message !== 'center_unavailable') throw err;
      world.append(muted('Инвентарь недоступен. Проверьте файл world.json и журнал наблюдений в Core.'));
    }
  }

  async function automation() {
    const {paused, notifications} = await get('inbox');
    const rules = panel('Фоновые правила', row(pill(paused ? 'На паузе' : 'Пауза снята'),
      button(paused ? 'Возобновить' : 'Приостановить', () => change(paused ? 'rules.resume' : 'rules.pause', {},
        paused ? 'Возобновить настроенные владельцем правила?' : 'Приостановить новые срабатывания правил?', automation)),
      button('Обновить', automation)), muted('Пауза блокирует новые проверки, анализ и доставку сводок. Для правил Core также нужны исполнитель и расписание в proactive.json.'));
    const inbox = panel('Уведомления');
    if (!notifications.length) inbox.append(muted('Непрочитанных уведомлений нет.'));
    for (const n of notifications) inbox.append(stack(row(heading(safe(n.rule)), pill(safe(n.outcome)), muted(date(n.created_ms))),
      n.report ? details('Отчёт', n.report) : null, row(button('Прочитано', () => change('ack', {id: n.id},
        n.report ? 'Подтвердить прочтение и удалить отчёт?' : null, automation, 'Отмечено прочитанным')))));
    page.replaceChildren(rules, inbox);
  }

  async function system() {
    const {doctor, usage, pending, estimated, local_only, tools} = await get('system');
    const offline = 'Подтвердите, что демон, исполнители и другие клиенты остановлены. ';
    const context = stack();
    const health = panel('Диагностика Core', row(doctor ? pill('Проверка пройдена') : pill('Проверка не пройдена'),
      doctor ? muted(`Версия ${doctor.version} · схема ${doctor.core_schema}`) : muted('Проверьте рабочую область командой jarvis doctor.'), button('Обновить', system)),
      muted(local_only ? 'Сетевая диагностика отключена.' : 'Сетевая диагностика запрашивает разрешение отдельно от чата.'),
      muted(`Незакрытые резервы токенов: ${pending}`),
      estimated?.calls ? muted(`По оценке: ${estimated.tokens} токенов за ${estimated.calls} запросов. Это часть общего расхода, а не счёт провайдера.`) : null,
      pending ? stack(div('warn', 'Дождитесь завершения работы и нажмите «Обновить». Если резерв остался, не повторяйте запрос. Увеличение лимита не снимет блокировку.'),
        el('details', {}, el('summary', {}, 'Как сверить расход'), stack(
          muted('Остановите панель, демон, исполнителей, другие клиенты и локальную модель. Для Docker выполните bash start.sh stop в каталоге релиза. Сохраните защищённую копию рабочей области или тома.'),
          muted('Укажите вместо PATH путь к рабочей области Core:'),
          pre('jarvis budget inspect --workspace PATH'),
          muted('В Docker вместо этого выполните в каталоге релиза:'),
          pre('JARVIS_IMAGE="jarvis-web:${PWD##*/}" docker compose --env-file /dev/null -p "${COMPOSE_PROJECT_NAME:-jarvis-web}" run --rm --no-deps core budget inspect --workspace /data/private/core'),
          muted('Сверьте каждую запись с данными провайдера. Поле tokens — резерв, а не фактический расход. Если расход неизвестен, оставьте резерв открытым.'),
          muted('Только владелец может закрыть резерв. Для ID от 0 укажите в TOKENS исходный резерв, в CHARGE — сумму не ниже резерва и подтверждённого расхода, в REFERENCE — ссылку на основание без секретов.'),
          pre('jarvis budget reconcile --workspace PATH --id ID --expected TOKENS --charge CHARGE --evidence REFERENCE --workers-stopped'),
          muted('В Docker замените inspect на reconcile в команде выше и добавьте аргументы начиная с --id. Перед запуском снова проверьте резервы и лимиты.')))) : null,
      row(button('Статистика контекста', async () => {
        const report = await get('context');
        if(!report.samples.length)return context.replaceChildren(muted('Замеров контекста Core пока нет. Расход чата показан в общих лимитах.'));
        context.replaceChildren(muted(`Замеров: ${report.samples.length} · Кэш: ${report.cache_tokens ?? 'нет данных'} · Рассуждение: ${report.reasoning_tokens ?? 'нет данных'}`), details('Замеры и оценки', report));
      })), context);
    const limits = panel('Общие лимиты', muted('Перед изменением лимитов или созданием копии остановите демон, исполнителей и другие клиенты.'),
      muted('После изменения лимита токенов укажите такое же значение в настройках провайдера и других клиентов.'));
    for (const [kind, label] of [['tool', 'Вызовы инструментов'], ['inference', 'Токены']]) {
      const {used, limit: expected} = usage[kind];
      const line = row(heading(label), pill(`${used} / ${expected ?? 'не задан'}`));
      if (Number.isSafeInteger(expected)) {
        const amount = input(16);
        amount.inputMode = 'numeric';
        line.append(field('Новый лимит', amount), button('Изменить', () => {
          const limit = Number(amount.value);
          if (!/^\d+$/.test(amount.value) || !Number.isSafeInteger(limit) || limit < used || limit === expected) return toast('Укажите другой целый лимит не ниже расхода.');
          return change('budget', {kind, expected, limit, offline: true}, `${offline}${label}: ${expected} → ${limit}?`, system);
        }));
      }
      limits.append(line);
    }
    const backup = panel('Резервная копия Core', muted('Новый каталог panel-backup в рабочей области. Без перезаписи, памяти и конфигурации. Перенесите копию в защищённое хранилище.'),
      row(button('Создать копию', () => change('backup', {offline: true}, `${offline}Создать снимок Core в panel-backup?`, system, 'Снимок создан в panel-backup'))));
    const catalog = panel('Инструменты', muted('Вызовы разрешает брокер Core. Каталог не даёт прав.'));
    for (const t of tools) catalog.append(stack(row(heading(t.id), pill(t.risk === 'write' ? 'Запись' : 'Чтение'), muted(t.executor)),
      details(t.purpose, t)));
    page.replaceChildren(div('two', health, backup), limits, catalog);
  }
  await ({tasks, memory: library, skills: library, devices, automation, system})[section]();
}
