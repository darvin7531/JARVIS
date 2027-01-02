// Owner control stays outside transcripts, tool observations and the ordinary cloud chat.
export async function guide(ui,thread,draft,saved){
  const {api,config,div,row,muted,button,go,sidebar,explain}=ui;
  const text=draft.value.trim();
  const last=thread.lastElementChild;
  const clarify=last?.cityTicket;
  if(clarify)delete last.cityTicket;
  const moduleRequest=text.match(/^(\/модуль [а-яёa-z][а-яёa-z0-9_-]{1,30}:\s*.+)$/i);
  const ask=moduleRequest||text.match(/^\/(?:настрой|settings)\s+(.+)$/i)||
    text.match(/^((?:перенеси|настрой|измени|поставь|отключи|выключи|поменяй) .*(?:сводк|уведомлени|настройки JARVIS|настройки панели).*)$/i);
  if(!(saved.key().id&&/^(?:а\s|(?:на )?(?:послезавтра|завтра|сейчас)[?!. ]*$)/i.test(text))&&!clarify&&!ask&&!/^(?:\/(?:модул|запусти|удали модуль)|посчитай|вычисли|сколько будет|переведи|конвертируй|отсортируй строки|убери дубли|статистика текста|форматируй json|покажи очередь|мои задания|что в очереди|мои задачи|покажи задачи|покажи лимиты|сколько осталось токенов|остаток токенов|(?:(?:ну|так) )?(?:найди|поищи|посмотри|глянь|узнай|проверь|покажи) |(?:какой )?курс |сколько стоит |часы работы |расписание рейсов )|погод[ау]|(?:^|\s)(?:цен[аы]|стоимость|стоит|стоят) |новост|источник|следи за|отслежива|наблюдай за|мониторь|умеешь|что ты можешь|какие у тебя возможности|^(?:track|follow) /i.test(text))return false;
  const area=div('reply guide-answer');area.setAttribute('role','status');
  const show=(...nodes)=>{
    area.replaceChildren(...nodes);
    if(!area.isConnected||thread.lastElementChild!==area)return;
    const composer=draft.closest('.compose');
    const space=innerHeight-(composer?.offsetHeight||0)-48;
    if(area.offsetHeight>space)area.scrollIntoView({block:'start'});
    else window.scrollTo(0,document.body.scrollHeight);
  };
  const cancel=button('Отмена',()=>show(muted('Отменено. Изменений нет.')),'ghost');
  const fresh=()=>area.isConnected&&thread.querySelector('.guide-answer:last-child')===area;
  const open=page=>page==='watch'?sidebar.watch():page==='autonomy'?document.getElementById('autonomy').click():go(page);
  let local;
  if(!ask||moduleRequest){
    local=await api('guide.local',{text,clarify,session:{...saved.key(),context:false}});
    if(!local&&!moduleRequest)return false;
    if(local?.session)saved.commit(local.session);
  }
  if(!thread.isConnected)return true;
  for(const old of thread.querySelectorAll('.guide-answer button[id]'))old.removeAttribute('id');
  if(draft.value.trim()===text)draft.value='';
  thread.querySelector('.empty')?.remove();
  thread.append(div('bubble mine',text),area);
  if(local){
    if(local.clarify)area.cityTicket=local.clarify;
    if(!local.lookup&&!local.ticket){show(div('bubble',local.reply));return true}
    const confirm=button(local.lookup?'Подтвердить запрос':'Удалить модуль',async()=>{
      if(!fresh())return show(muted('Запрос устарел.'));
      show(muted('Выполняю…'));
      try{
        const result=await api(local.lookup?'guide.lookup':'guide.remove',{ticket:local.lookup||local.ticket});
        if(result.session&&thread.isConnected)saved.commit(result.session);
        show(div('bubble',result.reply));
      }catch(e){show(muted(explain(e)))}
    },'primary');
    confirm.id=local.lookup?'guide-lookup':'guide-remove';
    show(div('bubble',local.reply),row(confirm,cancel));return true;
  }
  const destination={kind:config.kind,base_url:config.base_url,model:config.models.t2};
  const run=button(moduleRequest?'Разрешить подготовку модуля':'Предложить настройку',async()=>{
    if(!fresh())return show(muted('Запрос устарел. Повторите команду.'));
    show(muted('Готовлю предложение…'));
    try{
      const result=await api(moduleRequest?'guide.module':'guide.ask',{text:ask[1],destination,public:true});
      if(!fresh())return show(muted('Предложение устарело. Изменений нет.'));
      if(!result.ticket&&!result.page)return show(div('bubble',result.reply),result.tokens?muted(`${result.tokens} токенов${result.estimated?' · оценка':''}`):null);
      const action=result.page?button('Открыть раздел',()=>open(result.page)):button(moduleRequest?'Сохранить модуль':'Применить',async()=>{
        if(!fresh())return show(muted('Предложение устарело. Изменений нет.'));
        show(muted('Сохраняю…'));
        try{show(div('bubble',(await api('guide.apply',{ticket:result.ticket})).reply))}
        catch(e){show(muted(explain(e)))}
      },'primary');
      if(result.ticket)action.id='guide-apply';
      show(div('bubble',result.reply),muted(`${result.tokens} токенов${result.estimated?' · оценка':''}`),row(action,cancel));
    }catch(e){show(muted(explain(e)))}
  },'primary');
  run.id='guide-ask';
  show(muted(`Один запрос T2 · ${destination.model} · ${destination.base_url}. Возможна оплата. Отправятся только команда ниже и справочник функций. Не вводите секреты.`),
    div('bubble',moduleRequest?text.slice(text.indexOf(':')+1).trim():ask[1]),row(run,cancel));
  return true;
}