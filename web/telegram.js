const errors={
  telegram_token:'Проверьте токен бота в @BotFather.',
  telegram_webhook:'У бота уже настроен вебхук. Создайте отдельного бота для JARVIS.',
  telegram_unavailable:'Telegram недоступен. Попробуйте позже.',
  telegram_rejected:'Telegram отклонил запрос. Проверьте токен и доступ бота к чату.',
  stale_review:'Данные изменились. Нажмите «Обновить» и проверьте их заново.',
  local_only:'Политика Core запрещает сетевой доступ.'
};
const message=code=>Object.hasOwn(errors,code)?errors[code]:'Не удалось выполнить запрос. Обновите состояние Telegram.';

export function renderTelegram(panel,{api,el,div,row,button,field,input,muted,go}){
  const status=el('span',{role:'status'});
  const refresh=button('Обновить',()=>run('status'),'ghost');
  const body=div('stack');
  panel.append(div('row spread',el('h2',{},'Telegram'),refresh),status,body);
  let revision;
  async function run(op,data){
    panel.disabled=true;
    status.hidden=false;status.className='muted';status.textContent='Подождите…';
    try{
      const state=await api('telegram.'+op,op==='status'?{}:{revision,...data});
      render(state);
      revision=state.revision;
      status.className=state.error?'warn':'accent';
      status.textContent=state.error?message(state.error):op==='save'?'Сохранено':'';
      status.hidden=!status.textContent;
    }catch(e){
      status.className='failure';status.textContent=message(e.message);
      if(e.message==='stale_review')body.replaceChildren();
    }finally{panel.disabled=false}
  }
  const check=(box,label)=>el('label',{className:'check'},box,label);
  const checkbox=(id,checked=false)=>el('input',{id,type:'checkbox',autocomplete:'off',checked});
  function render({bot,candidate,linked,enabled,notices,tasks=false,current,ready,link,revision:next,deliveries=[],
                   notice_text=false,task_text=false,replies=false,feedback=false}){
    if(next===revision&&!link)link=body.querySelector('a')?.href;
    body.replaceChildren();
    if(!bot){
      const secret=input('telegram-token','password');
      const connect=button('Подключить бота',()=>{
        const token=secret.value.trim();
        secret.value='';connect.disabled=true;
        run('connect',{token});
      },'primary');
      connect.disabled=true;
      secret.oninput=()=>{connect.disabled=!secret.value.trim()};
      body.append(muted('Создайте отдельного бота командой /newbot у @BotFather. Telegram видит сообщения и ответы бота.'),
        field('Токен от @BotFather',secret),row(connect));
      return;
    }
    body.append(row(div('pill','@'+bot.username),muted('Бот · ID '+bot.id)));
    const disconnect=button('Отключить бота',()=>{
      if(confirm('Удалить токен бота и привязку в JARVIS? Чат и уведомления отключатся.'))run('disconnect');
    },'danger');
    if(!linked){
      if(candidate){
        const match=checkbox('telegram-match');
        const accept=button('Подтвердить привязку',()=>run('confirm',{request:candidate.request}),'primary');
        accept.disabled=true;
        match.onchange=()=>{accept.disabled=!match.checked};
        body.append(row('Запрос от',el('bdi',{},candidate.name)),
          check(match,`Я сверил ID ${candidate.id} — это мой аккаунт Telegram.`),row(accept));
      }else if(link){
        if(!/^https:\/\/t\.me\/\w+\?start=[\w-]+$/.test(link)||new URL(link).pathname!=='/'+bot.username)throw Error('telegram_rejected');
        body.append(el('a',{href:link,target:'_blank',rel:'noopener noreferrer'},'Открыть в Telegram'),
          muted('В личном чате нажмите «Запустить», затем вернитесь и нажмите «Обновить». Ссылка действует 5 минут. Не пересылайте её.'));
      }else body.append(muted('Привяжите личный чат. Для подтверждения потребуется сверить ваш ID.'));
      body.append(row(button(candidate||link?'Новая ссылка':'Создать ссылку',()=>run('begin'),candidate||link?'':'primary'),disconnect));
      return;
    }
    const chat=checkbox('telegram-chat',enabled&&ready&&!!current);
    chat.disabled=!ready||!current;
    const notify=checkbox('telegram-notices',notices);
    const completed=checkbox('telegram-tasks',tasks);
    const reply=checkbox('telegram-replies',replies);
    const noticeText=checkbox('telegram-notice-text',notice_text);
    const watchFeedback=checkbox('telegram-feedback',feedback);
    const taskText=checkbox('telegram-task-text',task_text);
    const save=button('Сохранить',()=>run('save',{
      enabled:chat.checked,notices:notify.checked,tasks:completed.checked,current,
      replies:reply.checked,notice_text:noticeText.checked,task_text:taskText.checked,feedback:watchFeedback.checked
    }),'primary');
    const grants=[[chat,reply],[notify,noticeText],[noticeText,watchFeedback],[completed,taskText]];
    const update=()=>{
      for(const [parent,child] of grants){
        child.disabled=!parent.checked;
        if(child.disabled)child.checked=false;
      }
      save.disabled=chat.checked===enabled&&notify.checked===notices&&completed.checked===tasks&&
        reply.checked===replies&&noticeText.checked===notice_text&&taskText.checked===task_text&&
        watchFeedback.checked===feedback;
    };
    for(const [parent,child] of grants)parent.onchange=child.onchange=update;
    update();
    body.append(row(el('bdi',{},linked.name),el('strong',{},'ID '+linked.user)),
      muted('Telegram видит ваши сообщения и ответы JARVIS. Пишите только публичный текст.'));
    if(deliveries.length){
      const labels={accepted:'Принято Telegram',rejected:'Отправка отклонена',unknown:'Нет подтверждения'};
      const kinds={reply:'Ответ',pointer:'Подсказка о полном ответе',review:'Запрос согласования',task:'Задание',notice:'Уведомление'};
      const log=div('stack',el('strong',{},'Последние отправки'),muted('Принято не значит прочитано. При сбое повторной отправки нет.'));
      for(const item of deliveries){
        const stamp=new Date(item.created*1000).toLocaleString('ru-RU',{dateStyle:'short',timeStyle:'short'});
        const jobs=item.kind==='review'||item.kind==='task';
        const title=jobs?'Открыть очередь':item.kind==='notice'?'Открыть уведомление':'Открыть ответ';
        const open=()=>jobs?go('jobs',item.job):go('chat',{id:item.chat,seq:item.seq});
        log.append(row(muted(`${stamp} · ${kinds[item.kind]}`),
          div(item.status==='accepted'?'muted':'warn',labels[item.status]),button(title,open,'ghost')));
      }
      body.append(log);
    }
    if(enabled&&!ready)body.append(div('warn','Чат приостановлен. Если вы сменили модель, сохраните настройки с выключенным чатом, проверьте режим в «Автономности» и заново подтвердите отправку сообщений новой модели.'));
    else if(chat.disabled)body.append(div('warn','Для чата подключите облачную модель и разрешите публичные сообщения в «Моделях». В «Автономности» сохраните режим «Самостоятельный».'));
    const consent=el('span',{},'Включить чат и разрешить отправку моих сообщений облачной модели T2');
    if(!chat.disabled)consent.append(': ',el('bdi',{dir:'ltr'},current.model),el('br'),
      el('small',{},current.kind==='anthropic'?'Anthropic':'OpenAI API',' · ',el('bdi',{dir:'ltr'},current.base_url)));
    body.append(check(chat,consent),
      check(reply,'Когда я нажимаю «Ответить» на сообщение бота, разрешаю передать текст этого сообщения облачной модели T2 как контекст.'),
      muted('Прямые ответы остаются в Telegram. Уведомления приходят в активную панель, а если она неактивна — в личный чат Telegram, даже при выключенном чате с моделью.'),
      check(notify,'Получать уведомления о наблюдениях. По умолчанию — без содержимого.'),
      check(noticeText,'Разрешаю включать в уведомления Telegram тему, анализ, ссылки и персональные совпадения.'),
      check(watchFeedback,'Разрешаю менять наблюдения ответом на сообщение бота без передачи модели'),
      muted('Ответьте на уведомление точной фразой: «Прочитано». Для целей — «Больше такого» или «Меньше такого». '+
        'Для обычных наблюдений и целей — «Приостанови наблюдение». '+
        'Если в очереди отложены новости или в сводке разные темы, измените настройки в панели.'),
      muted('Время сводки можно изменить в «Наблюдении».'),
      check(completed,'Получать уведомления о завершении задач. По умолчанию — без текста и результатов.'),
      check(taskText,'Разрешаю присылать в Telegram готовые публичные ответы из фоновых задач без сырых результатов инструментов.'),
      row(save),div('row rule',button('Отвязать аккаунт',()=>{
        if(confirm('Отключить чат и уведомления? Бот останется в JARVIS.'))run('unlink');
      }),disconnect));
  }
  return run('status');
}
