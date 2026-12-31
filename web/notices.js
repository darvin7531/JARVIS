// A notice is never implicit chat history.
export function notice({el,div,row,muted},turn){
  const local=turn.source==='local:interests'||turn.source==='local:initiative';
  const url=local?null:new URL(turn.source);
  const stamp=new Date(turn.created*1000).toLocaleString('ru-RU',{day:'numeric',month:'short',hour:'2-digit',minute:'2-digit'});
  const link=local?muted('Из сохранённых чатов'):el('a',{href:url.href,target:'_blank',rel:'noreferrer',title:url.href},url.hostname+' ↗');
  return el('article',{className:'watch-notice'},row(el('strong',{},turn.text),muted(stamp)),
    div('bubble',turn.reply),row(local?null:muted('Источник'),link));
}

export function observe(view,saved,ui,display,busy){
  async function seen(){
    await ui.api('session.seen',saved.key());
    ui.sidebar.load();
  }
  if(saved.watch)view.watchKey=saved.key;
  view.watchUpdate=async(unread)=>{
    if(busy()||document.hidden||!view.isConnected)return;
    const {id,revision}=saved.key();
    const next=await ui.api('session.open',{id});
    if(!view.isConnected||busy()||saved.key().revision!==revision)return;
    if(next.revision!==revision){
      const added=next.turns.slice(saved.count());
      // Withdrawals change existing notices, not the unread count or the draft.
      const bubbles=view.querySelectorAll('.watch-notice .bubble');
      let index=0;
      for(const turn of next.turns.slice(0,saved.count())){
        if(!turn.source)continue;
        const bubble=bubbles[index++];
        if(bubble&&bubble.textContent!==turn.reply)bubble.textContent=turn.reply;
      }
      if(added.some(turn=>!turn.source))return;
      const bottom=window.scrollY+innerHeight>=document.body.scrollHeight-140;
      for(const item of added)display(item);
      saved.commit(next);
      if(added.length&&bottom)window.scrollTo(0,document.body.scrollHeight);
    }
    if(unread)await seen();
  };
  if(saved.watch&&!document.hidden)seen().catch(()=>{});
}

export function alerts({api,toast},sidebar){
  let previous='';
  async function update(){
    if(!sidebar.aside.isConnected)return;
    try{
      if(!document.hidden){
        const view=document.getElementById('content');
        const key=view?.watchKey?.();
        const badge=await api('watch.badge',key?{chat:key.id}:{});
        const pending=key?badge.pending:badge;
        const token=JSON.stringify(pending);
        const active=document.querySelector('#conversations [aria-current="page"]')?.dataset.id;
        const unread=pending.some(item=>item.chat===active);
        if(unread||(key&&badge.revision>key.revision))await view?.watchUpdate?.(unread);
        else if(pending.length&&token!==previous){
          await sidebar.load();
          toast('JARVIS нашёл обновления. Откройте чат «Наблюдение».');
        }
        previous=token;
      }
    }catch{ /* Keep the unread marker until a successful open. */ }
    if(sidebar.aside.isConnected)setTimeout(update,6000);
  }
  update();
}
