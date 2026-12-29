import {monitorJobs} from './jobs.js';
import {renderAutonomy} from './autonomy.js';
import {renderWatch} from './watch.js';

export function navigation({el,div,button,icon,api,go,pages,explain}){
  const groups=[
    ['Основные',['models','voice','devices','security','system','home']],
    ['Работа',['jobs','tasks','plans','project','research','automation']],
    ['Агент и данные',['agent','team','specialists','memory','skills','extensions']]
  ];
  const nav=el('nav',{ariaLabel:'Разделы настроек'});
  const watchOpen=button('Наблюдение',()=>watch());
  watchOpen.id='watch-open';
  watchOpen.prepend(icon('M2 12Q12 -3 22 12Q12 27 2 12Z M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0'));
  for(const [name,keys] of groups){
    const group=el('section',{},el('h3',{},name));
    for(const key of keys){
      const [title,path]=pages[key];
      const item=button(title,()=>go(key));
      item.prepend(icon(path));item.dataset.page=key;group.append(item);
      if(key==='research')group.append(watchOpen);
    }
    nav.append(group);
  }
  const tools=div('settings-chat');
  const close=button('',()=>dialog.close(),'ghost');
  close.id='settings-close';close.ariaLabel='Закрыть настройки';close.append(icon('M6 6l12 12M6 18L18 6'));
  const logout=button('Выйти',async()=>{await api('logout');location.reload()},'ghost');
  logout.prepend(icon('M10 4H4v16h6 M9 12h12 M17 8l4 4-4 4'));
  const title=el('h2',{},'Настройки');
  const home=div('',nav,tools);
  const back=button('',showHome,'ghost');
  back.ariaLabel='Назад к настройкам';back.append(icon('M20 12H4 M11 5l-7 7 7 7'));back.hidden=true;
  const autonomy=button('Автономность',()=>{
    const view=div('autonomy');
    subview(autonomy,view);
    renderAutonomy(view,{el,div,button,api,explain});
  });
  autonomy.id='autonomy';
  const dialog=el('dialog',{id:'preferences',ariaLabel:'Настройки'},
    div('row settings-heading',back,title,autonomy,close),home);
  const watchView=div('watch stack');
  const editWatch=renderWatch(watchView,{el,div,button,api,explain});
  function watch(text){
    drawer(false);
    subview(watchOpen,watchView);
    editWatch(text);
  }
  let opener;
  function subview(entry,view){
    opener=entry;
    dialog.querySelector('.autonomy,.watch')?.remove();
    home.hidden=autonomy.hidden=true;back.hidden=false;
    title.textContent=entry.textContent;dialog.append(view);
    if(!dialog.open)dialog.showModal();
    dialog.scrollTop=0;back.focus();
  }
  function showHome(){
    dialog.querySelector('.autonomy,.watch')?.remove();
    home.hidden=autonomy.hidden=false;back.hidden=true;
    title.textContent='Настройки';
    if(dialog.open){dialog.scrollTop=0;opener.focus()}
  }
  dialog.onclick=e=>{if(e.target===dialog){
    const r=dialog.getBoundingClientRect();
    if(e.clientX<r.left||e.clientX>r.right||e.clientY<r.top||e.clientY>r.bottom)dialog.close();
  }};
  const settings=button('Настройки',()=>{drawer(false);showHome();dialog.showModal();dialog.scrollTop=0});
  settings.id='settings';settings.ariaHasPopup='dialog';
  settings.prepend(icon('M10 2h4l.6 2.4 2 .9 2.2-1.1 2.8 3-1.2 2 .8 2 2.2.6v3l-2.6.7-.9 1.8 1.1 2-2.6 2.5-2.2-1.2-2 .8-.5 2h-4l-.6-2.4-2-.9-2.1 1-2.7-2.8 1.2-2-.8-2L1 14v-4l2.4-.6.9-2-1.1-2.1L6 2.8l2.1 1.3 1.5-.6z M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0'));
  const create=button('Новый чат',()=>go('chat',{id:null}),'primary');
  create.id='session-new';create.prepend(icon('M5 12h14M12 5v14'));
  settings.disabled=create.disabled=true;
  const search=el('input',{id:'session-search',type:'search',placeholder:'Поиск по чатам',ariaLabel:'Поиск по чатам',maxLength:256,autocomplete:'off'});
  const results=el('div',{id:'conversations',ariaLabel:'Сохранённые чаты',ariaLive:'polite'});
  const filter=div('sidebar-search',icon('M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0M15 15l6 6'),search);
  filter.hidden=true;
  const aside=el('aside',{id:'sidebar',ariaLabel:'Чаты'},create,filter,results,settings);
  const openSearch=()=>{
    dialog.close();
    if(matchMedia('(max-width:800px)').matches)drawer(true);
    filter.hidden=false;search.focus();search.select();
  };
  const find=button('Найти чат',openSearch,'ghost');
  find.id='find-chat';find.prepend(icon('M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0M15 15l6 6'));
  home.append(div('row spread settings-footer',find,logout));
  document.addEventListener('keydown',e=>{
    if((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==='k'&&!document.querySelector('dialog[open]:not(#preferences)')){
      e.preventDefault();openSearch();
    }
  });
  aside.onfocusout=e=>{if(!search.value&&!aside.contains(e.relatedTarget))filter.hidden=true};
  const menu=button('',()=>drawer(true),'menu ghost');menu.ariaLabel='Чаты';menu.ariaExpanded='false';
  menu.setAttribute('aria-controls','sidebar');menu.append(icon('M3 5h18 M3 12h18 M3 19h18'));
  const backdrop=el('div',{className:'backdrop',onclick:()=>drawer(false)});
  function drawer(open){
    const shell=document.getElementById('shell');
    shell.classList.toggle('open',open);menu.ariaExpanded=String(open);
    shell.querySelector('main').inert=open;
    if(open)create.focus();else if(aside.contains(document.activeElement))menu.focus();
  }
  aside.onkeydown=e=>{
    if(e.key!=='Escape')return;
    if(!filter.hidden){
      e.preventDefault();clearTimeout(timer);search.value='';filter.hidden=true;load();create.focus();
    }else drawer(false);
  };
  matchMedia('(max-width:800px)').onchange=()=>drawer(false);
  let active,timer,version=0;
  function paint(items){
    results.replaceChildren();
    if(!items.length)results.append(div('muted',search.value?'Нет совпадений':'Здесь появятся ваши чаты'));
    for(const item of items){
      const b=button('',()=>go('chat',{id:item.id}),'session-item');
      b.title=item.title;b.dataset.id=item.id;
      b.append(el('span',{dir:'auto'},item.title));
      if(item.unread)b.append(el('small',{className:'accent'},`Новых сообщений: ${item.unread}`));
      if(item.id===active)b.ariaCurrent='page';
      if(item.excerpt)b.append(el('small',{dir:'auto'},item.excerpt));
      results.append(b);
    }
  }
  async function load(){
    const n=++version;
    try{
      const items=await api('session.list',{query:search.value});
      if(n===version)paint(items);
      return items;
    }catch(e){if(n===version)results.replaceChildren(div('failure',explain(e)));return []}
  }
  search.oninput=()=>{
    clearTimeout(timer);version++;results.replaceChildren();timer=setTimeout(load,150);
  };
  function current(chat){
    active=chat.id;
    document.getElementById('title').textContent=chat.title||'Новый чат';
    for(const b of results.children)b.removeAttribute('aria-current');
    if(active){
      const row=Array.from(results.children).find(b=>b.dataset.id===active);
      if(row)row.ariaCurrent='page';
    }
  }
  function enter(key){
    if(dialog.open)dialog.close();
    drawer(false);tools.replaceChildren();
    clearTimeout(timer);search.value='';filter.hidden=true;version++;
    active=null;
    for(const b of results.children)b.removeAttribute('aria-current');
    for(const b of nav.querySelectorAll('button'))b.classList.toggle('selected',b.dataset.page===(key==='experience'?'jobs':key));
    settings.classList.toggle('selected',key!=='chat');
    if(key!=='chat')load();
  }
  function enable(){create.disabled=settings.disabled=false;monitorJobs(nav,{api,el},settings)}
  return {aside,menu,backdrop,dialog,tools,enter,enable,load,current,watch};
}
