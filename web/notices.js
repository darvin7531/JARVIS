// A notice is never implicit chat history.
export function notice({el,div,row,muted},turn){
  const digest=turn.source.startsWith('local:digest-');
  const local=digest||turn.source==='local:interests'||turn.source==='local:initiative';
  const url=local?null:new URL(turn.source);
  const stamp=new Date(turn.created*1000).toLocaleString('ru-RU',{day:'numeric',month:'short',hour:'2-digit',minute:'2-digit'});
  const link=local?muted(digest?'Проверка наблюдений':'Из сохранённых чатов'):el('a',{href:url.href,target:'_blank',rel:'noreferrer',title:url.href},url.hostname+' ↗');
  return el('article',{className:'watch-notice'},row(el('strong',{},turn.text),muted(stamp)),
    div('bubble',turn.reply),turn.original?el('details',{},el('summary',{},'Оригинал'),el('pre',{},turn.original)):null,
    row(local?null:muted('Источник'),link));
}

export function observe(view,saved,ui,display,busy){
  // The watch chat can stay visible behind another window long after the owner left.
  const present=()=>ui.sidebar.present?.()??(!document.hidden&&document.hasFocus());
  async function seen(){
    if(!present()||!view.isConnected)return;
    await ui.api('session.seen',saved.key());
    ui.sidebar.load();
  }
  if(saved.watch)view.watchKey=saved.key;
  view.watchUpdate=async(unread)=>{
    if(busy()||document.hidden||!view.isConnected||(unread&&!present()))return;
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

function preview(text){
  const card=document.createElement('section');
  card.className='panel';card.ariaLabel='JARVIS';
  Object.assign(card.style,{position:'fixed',top:'12px',right:'12px',zIndex:6,
    width:'min(24rem, 100vw - 24px)',maxHeight:'45dvh',overflow:'auto',padding:'12px 16px',
    borderColor:'var(--accent)',boxShadow:'0 10px 35px #0006'});
  const heading=document.createElement('div');heading.className='row spread';
  const title=document.createElement('strong');title.className='accent';title.textContent='JARVIS';
  const close=document.createElement('button');
  close.type='button';close.className='ghost';close.ariaLabel='Закрыть уведомление';
  close.textContent='×';close.onclick=()=>card.remove();
  heading.append(title,close);
  const message=document.createElement('p');message.role='status';message.dir='auto';
  const hint=document.createElement('small');
  hint.textContent='Полный текст — в чате или в разделе «Настройки → Очередь».';
  card.append(heading,message,hint);
  const modal=document.querySelector('dialog:modal');
  (modal||document.body).append(card);
  modal?.addEventListener('close',()=>card.remove(),{once:true});
  message.style.whiteSpace='pre-wrap';
  message.style.overflowWrap='anywhere';
  message.textContent=text;
  return card;
}

function presence(api,aside){
  const tab=Array.from(crypto.getRandomValues(new Uint8Array(16)),b=>b.toString(16).padStart(2,'0')).join('');
  const focused=()=>aside.isConnected&&document.visibilityState==='visible'&&document.hasFocus();
  let until=Date.now()+90000,timer,pending,card;
  function leave(){
    if(!timer)return;
    clearTimeout(timer);
    timer=pending=null;
    card?.remove();
    api('panel.presence',{tab,active:false}).catch(()=>{});
  }
  async function beat(){
    if(!focused()||Date.now()>=until)return leave();
    timer=setTimeout(beat,Math.min(6000,until-Date.now()));
    if(pending)return;
    const request=pending=api('panel.presence',{tab,active:true});
    // Leaving invalidates a delayed reply, even after focus returns.
    const current=()=>request===pending&&focused()&&Date.now()<until;
    try{
      const event=await request;
      if(!event||!current())return;
      const {ticket,text}=event;
      if(typeof ticket!=='string'||!ticket||typeof text!=='string'||!text.trim())return;
      card?.remove();
      card=preview(text);
      // Allow a paint before confirming delivery.
      await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
      if(current()&&card.getClientRects().length)await api('panel.received',{tab,ticket});
    }catch{ /* Presence is optional; watch alerts keep polling independently. */ }
    finally{if(request===pending)pending=null}
  }
  function resume(){if(!timer)beat()}
  function activity(event){
    if(!event.isTrusted||!focused())return;
    until=Date.now()+90000;
    resume();
  }
  // Programmatic scrolling also produces trusted scroll events. Only count direct input.
  for(const type of ['pointerdown','keydown','touchstart','touchmove','wheel'])
    window.addEventListener(type,activity,{capture:true,passive:true});
  window.addEventListener('blur',leave);
  window.addEventListener('pagehide',leave);
  window.addEventListener('focus',resume);
  window.addEventListener('pageshow',resume);
  document.addEventListener('visibilitychange',()=>document.hidden?leave():resume());
  resume();
  return ()=>!!timer&&focused()&&Date.now()<until;
}

export function alerts({api,toast},sidebar){
  sidebar.present=presence(api,sidebar.aside);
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
          if(sidebar.present()&&pending.some(item=>!item.routed))
            toast('JARVIS нашёл обновления. Откройте чат «Наблюдение».');
        }
        previous=token;
      }
    }catch{ /* Keep the unread marker until a successful open. */ }
    if(sidebar.aside.isConnected)setTimeout(update,6000);
  }
  update();
}
