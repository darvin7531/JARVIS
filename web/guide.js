// Owner control stays outside transcripts, tool observations and the ordinary cloud chat.
export async function guide(ui,thread,draft,saved){
  const {api,config,div,row,muted,button,go,sidebar,explain}=ui;
  const text=draft.value.trim();
  const ask=text.match(/^\/(?:настрой|settings)\s+(.+)$/i)||
    text.match(/^((?:перенеси|настрой|измени|поставь|отключи|выключи|поменяй) .*(?:сводк|уведомлени|настройки JARVIS|настройки панели).*)$/i);
  if(!ask&&!/новост|источники|следи за|отслежива|наблюдай за|мониторь|умеешь|что ты можешь|какие у тебя возможности|^(?:track|follow) /i.test(text))return false;
  const area=div('reply guide-answer');area.setAttribute('role','status');
  for(const old of thread.querySelectorAll('.guide-answer button[id]'))old.removeAttribute('id');
  const show=(...nodes)=>{area.replaceChildren(...nodes);area.scrollIntoView({block:'nearest'})};
  const cancel=button('Отмена',()=>show(muted('Настройки не изменены.')),'ghost');
  const fresh=()=>area.isConnected&&thread.querySelector('.guide-answer:last-child')===area;
  const open=page=>page==='watch'?sidebar.watch():page==='autonomy'?document.getElementById('autonomy').click():go(page);
  let local;
  if(!ask){
    local=await api('guide.local',{text,session:{...saved.key(),context:false}});
    if(!local)return false;
    if(local.session)saved.commit(local.session);
  }
  if(!thread.isConnected)return true;
  if(draft.value.trim()===text)draft.value='';
  thread.querySelector('.empty')?.remove();
  thread.append(div('bubble mine',text),area);
  if(local){show(div('bubble',local.reply));return true}
  const destination={kind:config.kind,base_url:config.base_url,model:config.models.t2};
  const run=button('Предложить настройку',async()=>{
    if(!fresh())return show(muted('Запрос устарел. Повторите команду.'));
    show(muted('Готовлю предложение…'));
    try{
      const result=await api('guide.ask',{text:ask[1],destination,public:true});
      if(!fresh())return show(muted('Предложение устарело. Изменений нет.'));
      const action=result.page?button('Открыть раздел',()=>open(result.page)):button('Применить',async()=>{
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
    div('bubble',ask[1]),row(run,cancel));
  return true;
}
