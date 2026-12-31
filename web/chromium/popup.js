const {local,session}=chrome.storage;
const status=document.querySelector('[role=status]'),button=document.querySelector('button');
const preview=document.querySelector('textarea');
const restart='Проверьте вкладки и срок запроса. Начните заново с карточки в JARVIS.';

// These functions run in the top frame's isolated world, never in the site's JS context.
function panel(origin,request,text){
  if(location.origin!==origin)return;
  const visible=e=>{
    const r=e.getBoundingClientRect();
    return r.width&&r.height&&e.checkVisibility({opacityProperty:true,visibilityProperty:true});
  };
  const cards=[...document.querySelectorAll('[data-browser-request][data-browser-id]')].filter(visible);
  if(cards.length!==1)return;
  const [card]=cards,{browserRequest:url,browserId:id}=card.dataset;
  const field=card.querySelector('textarea#browser-excerpt');
  if(!id||!field||!visible(field)||field.matches(':disabled')||field.readOnly||field.value)return;
  if(!request)return {url,id};
  if(request.url!==url||request.id!==id||request.expires<=Date.now())return;
  if(text){
    if(field.maxLength>=0&&text.length>field.maxLength)return;
    field.value=text;
    field.dispatchEvent(new Event('input',{bubbles:true}));
  }
  return true;
}

function excerpt(url){
  if(location.href!==url)return;
  function clipped(el,rect){
    const color=getComputedStyle(el).webkitTextFillColor;
    if(color==='rgba(0, 0, 0, 0)')return true;
    for(;el&&el!==document.body;el=el.parentElement){
      const style=getComputedStyle(el);
      if(style.clip!=='auto'||style.clipPath!=='none'||style.getPropertyValue('-webkit-text-security')!=='none')return true;
      if(style.overflow==='visible')continue;
      const box=el.getBoundingClientRect();
      if(rect.right<=box.left||rect.left>=box.right||rect.bottom<=box.top||rect.top>=box.bottom)return true;
    }
    return false;
  }
  const nodes=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);
  const range=document.createRange();
  let text='',last;
  for(let node; (node=nodes.nextNode())&&text.length<16000;){
    const el=node.parentElement;
    if(el.isContentEditable||el.closest('a,form,input,textarea,select,button,script,style,noscript,[hidden],[aria-hidden="true"],[role="textbox"]'))continue;
    if(!el.checkVisibility({opacityProperty:true,visibilityProperty:true,contentVisibilityAuto:true}))continue;
    range.selectNodeContents(node);
    const rect=range.getBoundingClientRect();
    if(!rect.width||!rect.height||rect.right+scrollX<=0||rect.bottom+scrollY<=0||clipped(el,rect))continue;
    if(last&&rect.top>=last.bottom)text+='\n';
    text+=node.data.slice(0,16000);
    last=rect;
  }
  return text.split('\n').map(line=>line.trim()).filter(line=>line&&
    !/(?:\w+:\/\/|https?:|mailto:|www\.|(?:^|\s)\/\S|[?&]\S|\S=\S|\b[\w-]+\.[a-z]{2,}\b)/i.test(line)
  ).join('\n').slice(0,8000);
}

async function inject(tabId,documentId,func,...args){
  const target=documentId?{tabId,documentIds:[documentId]}:{tabId};
  const [entry]=await chrome.scripting.executeScript({target,func,args});
  if(!entry?.documentId||!entry.result)throw Error();
  return entry;
}

function finish(message){
  preview.value='';
  preview.hidden=button.hidden=true;
  status.textContent=message;
}

function confirm(request,label,message,run){
  document.querySelector('#source').textContent=request.url;
  document.querySelector('#recipient').textContent=request.origin;
  document.querySelector('#route').hidden=false;
  status.textContent=message;
  button.textContent=label;
  button.hidden=false;
  button.onclick=()=>{
    button.disabled=true;
    navigator.locks.request('request',run).catch(()=>finish(restart));
  };
}

async function active(){
  const [tab]=await chrome.tabs.query({active:true,currentWindow:true});
  return tab;
}

async function open(){
  const {id:tabId,url}=await active(),site=new URL(url);
  const {origin}=await local.get('origin'),{pending}=await session.get('pending');
  if(origin&&origin===pending?.origin&&url===pending.url&&pending.expires>Date.now()){
    const page=await inject(tabId,null,excerpt,url);
    preview.value=page.result;
    preview.hidden=false;
    const selection=()=>preview.value.slice(preview.selectionStart,preview.selectionEnd).trim();
    button.disabled=true;
    preview.onselect=preview.onselectionchange=()=>button.disabled=!selection();
    confirm(pending,'Вставить в JARVIS','Выделите только нужный текст. Проверьте личные данные. Вставка не отправляет текст модели.',async()=>{
      const text=selection(),tab=await active();
      const {pending:current}=await session.get('pending');
      if(!text||tab.id!==tabId||tab.url!==url||current?.key!==pending.key||current.expires<=Date.now()||
         (await local.get('origin')).origin!==origin)throw Error();
      await inject(tabId,page.documentId,expected=>location.href===expected,url);
      await session.remove('pending');
      await inject(pending.tabId,pending.documentId,panel,origin,pending,text);
      finish('Текст вставлен. Вернитесь в JARVIS и проверьте его перед отправкой.');
    });
    return;
  }
  if(origin&&site.origin!==origin)return finish('Откройте точную страницу из запроса или начните с привязанной панели JARVIS.');
  if(site.protocol!=='https:'&&!(site.protocol==='http:'&&site.hostname==='127.0.0.1'&&site.port))throw Error();
  const {documentId,result}=await inject(tabId,null,panel,site.origin);
  const target=new URL(result.url);
  if(target.protocol!=='https:'||target.href!==result.url||target.username||target.password||/[?#]/.test(result.url))throw Error();
  const request={...result,origin:site.origin,tabId,documentId};
  confirm(request,origin?'Начать':'Привязать и начать',origin?'Проверьте адреса. Запрос действует 5 минут.':
    'Сверьте получателя с адресом своей панели JARVIS. Расширение запомнит этот адрес для следующих запросов.',async()=>{
    const pinned=(await local.get('origin')).origin;
    if((await active()).id!==tabId||pinned!==origin)throw Error();
    request.expires=Date.now()+300000;
    request.key=crypto.randomUUID();
    await inject(tabId,documentId,panel,site.origin,request);
    if(!origin)await local.set({origin:site.origin});
    await session.set({pending:request});
    finish('Откройте ссылку из карточки в другой вкладке и нажмите расширение на этой странице в течение 5 минут.');
  });
}

open().catch(()=>finish(restart));
