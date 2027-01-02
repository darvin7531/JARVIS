// Owner control stays outside transcripts, tool observations and the ordinary cloud chat.
export async function guide(ui,thread,draft,saved,track){
  const {api,config,div,row,muted,button,go,sidebar,explain}=ui;
  const text=draft.value.trim();
  const last=thread.lastElementChild;
  const clarify=last?.cityTicket;
  if(clarify)delete last.cityTicket;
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
  const result=await api('guide.local',{text,clarify,session:{...saved.key(),context:false}});
  if(!result)return false;
  const {ask,module:moduleRequest}=result;
  const local=ask?null:result;
  if(local?.session)saved.commit(local.session);
  if(!thread.isConnected)return true;
  for(const old of thread.querySelectorAll('.guide-answer button[id]'))old.removeAttribute('id');
  if(draft.value.trim()===text)draft.value='';
  thread.querySelector('.empty')?.remove();
  thread.append(div('bubble mine',text),area);
  if(local){
    if(local.ids){track(area,local.ids,local.session.count);return true}
    if(local.clarify)area.cityTicket=local.clarify;
    const price=local.price_ticket;
    if(!price&&!local.lookup&&!local.ticket){show(div('bubble',local.reply));return true}
    const confirm=button(price?'Включить наблюдение':local.lookup?'Подтвердить запрос':'Удалить модуль',async()=>{
      if(!fresh())return show(muted('Запрос устарел.'));
      show(muted('Выполняю…'));
      try{
        const result=await api(price?'guide.apply':local.lookup?'guide.lookup':'guide.remove',{ticket:price||local.lookup||local.ticket});
        if(result.session&&thread.isConnected)saved.commit(result.session);
        if(result.ids)track(area,result.ids,result.session.count);
        else show(div('bubble',result.reply));
      }catch(e){show(muted(explain(e)))}
    },'primary');
    confirm.id=price?'guide-price':local.lookup?'guide-lookup':'guide-remove';
    show(div('bubble',local.reply),row(confirm,cancel));return true;
  }
  const destination={kind:config.kind,base_url:config.base_url,model:config.models.t2};
  const run=button(moduleRequest?'Разрешить подготовку модуля':'Предложить настройку',async()=>{
    if(!fresh())return show(muted('Запрос устарел. Повторите команду.'));
    show(muted('Готовлю предложение…'));
    try{
      const result=await api(moduleRequest?'guide.module':'guide.ask',{text:ask,destination,public:true});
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
    div('bubble',moduleRequest?text.slice(text.indexOf(':')+1).trim():ask),row(run,cancel));
  return true;
}