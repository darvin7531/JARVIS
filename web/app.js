import {guide} from './guide.js';
import {alerts,notice,observe} from './notices.js';
import {navigation} from './navigation.js';
import {prepared} from './prepared.js';
import {confirmCloud,followCloud} from './cloud_chat.js';
import {proposal,monitor} from './assistant.js';
import {renderResearch} from './research.js';
import {renderExperience} from './experience.js';
import {renderPlans} from './plans.js';
import {renderSpecialists} from './specialists.js';
import {renderJobs} from './jobs.js';
import {renderProject} from './project.js';
import {sessions} from './sessions.js';
import {renderAgent} from './agent.js';
import {renderTeam} from './team.js';
import {renderTelegram} from './telegram.js';
import {extensionUI, intent} from './extensions.js';
import {renderControls} from './controls.js';
import {renderVoice, micButton, speakButton} from './voice.js';

const $ = id => document.getElementById(id);
const pages = {
  welcome:['Мастер настройки'],
  home:['Обзор','M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z'],
  chat:['Чат','M5 4h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H9l-6 4V6a2 2 0 0 1 2-2 M8 10h8 M8 14h5'],
  agent:['Агент','M12 3v4 M9 3h6 M4 8h16v12H4z M8 12v2 M16 12v2 M9 17h6 M2 13h2 M20 13h2'],
  research:['Исследование','M16 16l5 5 M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0 M6 10h8 M10 6v8'],
  jobs:['Очередь','M4 5h10 M4 11h7 M4 17h5 M21 15a5 5 0 1 1-10 0 5 5 0 0 1 10 0 M16 12v3l2 1'],
  plans:['Планы','M3 3h7v6H3z M14 3h7v6h-7z M8 15h8v6H8z M6 9v3h12V9 M12 12v3'],
  specialists:['Специалисты','M3 4h18v16H3z M7 9a2 2 0 1 0 4 0 2 2 0 1 0-4 0 M5 16a4 3 0 0 1 8 0 M15 9h3 M15 13h3'],
  team:['Команда','M15 20v-2a5 5 0 0 0-5-5H7a5 5 0 0 0-5 5v2 M12 7a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0 M16 4a3.5 3.5 0 0 1 0 7 M18 14a5 5 0 0 1 4 5'],
  project:['Проект','M3 5h7l2 3h9v12H3z M7 12l3 2-3 2 M13 16h4'],
  tasks:['Задачи','M9 5h12 M9 12h12 M9 19h12 M2 5l1 1 3-3 M2 12l1 1 3-3 M2 19h3'],
  memory:['Память','M4 6a8 3 0 1 0 16 0 8 3 0 1 0-16 0 M4 6v12a8 3 0 0 0 16 0V6 M4 12a8 3 0 0 0 16 0'],
  skills:['Навыки','M11 3l2.3 6.7L20 12l-6.7 2.3L11 21l-2.3-6.7L2 12l6.7-2.3z M19 2v5 M16.5 4.5h5'],
  extensions:['Расширения','M3 9h6V3h6v6h6v6h-6v6H9v-6H3z'],
  automation:['Автоматизация','M3 12a9 9 0 1 0 3-6.7L3 8 M3 3v5h5 M12 7v5l4 2'],
  models:['Модели','M12 2l10 5-10 5L2 7z M2 12l10 5 10-5 M2 17l10 5 10-5'],
  voice:['Голос','M9 5a3 3 0 0 1 6 0v7a3 3 0 0 1-6 0z M5 10v2a7 7 0 0 0 14 0v-2 M12 19v3'],
  devices:['Устройства','M3 4h18v13H3z M12 17v3 M8 21h8'],
  security:['Безопасность','M12 2l8 3v6q0 7-8 11-8-4-8-11V5z M8 12l3 3 5-6'],
  system:['Система','M3 6h7 M14 6h7 M3 12h12 M19 12h2 M3 18h3 M10 18h11 M10 4v4h4V4z M15 10v4h4v-4z M6 16v4h4v-4z']
};
function el(tag, props={}, ...children) {
  const node=document.createElement(tag);
  Object.assign(node,props);
  node.append(...children.filter(c=>c!=null));
  return node;
}
const div=(className,...nodes)=>el('div',{className},...nodes);
const stack=(...items)=>div('stack',...items);
const row=(...items)=>div('row',...items);
const muted=text=>div('muted',text);
const h=text=>el('h2',{},text);
const panel=(...items)=>div('panel stack',...items);
const button=(text,onclick,className='')=>el('button',{type:'button',onclick,className},text);
const field=(label,control)=>el('label',{},label,control);
const input=(id,type='text',value='')=>el('input',{id,type,value,autocomplete:'off',required:true});
const select=(id,items)=>el('select',{id},...Object.entries(items).map(([value,label])=>el('option',{value},label)));
const kv=(name,value)=>div('kv',muted(name),el('span',{},value));
const fmt=v=>v.toLocaleString('ru-RU');
function svg(tag, attrs, ...children){
  const node=document.createElementNS('http://www.w3.org/2000/svg',tag);
  for(const [key,value] of Object.entries(attrs))node.setAttribute(key,value);
  node.append(...children);return node;
}
function icon(d){return svg('svg',{viewBox:'0 0 24 24',class:'icon','aria-hidden':true},svg('path',{d,fill:'none',stroke:'currentColor','stroke-width':1.7,'stroke-linecap':'round','stroke-linejoin':'round'}))}
const brand=()=>div('brand',icon('M4 8l8-5 8 5v8l-8 5-8-5z M8 10l4-2 4 2v4l-4 2-4-2z M12 3v5M4 16l4-2m8 0 4 2'),'JARVIS');
function orbit(){
  const mark=svg('svg',{viewBox:'-125 -125 250 250',class:'orbit','aria-hidden':true});
  for(let i=0;i<34;i++)mark.append(svg('ellipse',{rx:40+i*1.55,ry:84-i*.78,fill:'none',stroke:'#76eccd','stroke-width':.85,opacity:.2+.55*i/34,transform:`rotate(${i*6})`}));
  for(let r of [12,22,32,104])mark.append(svg('circle',{r,stroke:'#96f9df','stroke-dasharray':r>32?'1 5':'none',opacity:.36,'stroke-width':1,fill:'none'}));
  mark.append(svg('circle',{r:5,fill:'#96f9df'}));return mark;
}
let timer,session,config,section,pending=false,refresh;
function toast(msg){const out=$('toast');out.textContent=msg;out.hidden=false;clearTimeout(timer);timer=setTimeout(()=>out.hidden=true,5000)}
const messages={
  usage_estimated:'Провайдер не вернул полный ответ. В лимите учтён весь резерв по оценке. Запрос не повторялся, чат доступен.',
  usage_pending:'Расход по прошлому запросу ещё не подтверждён. Если работа уже завершена, откройте «Система» и сверьте незакрытые резервы. Не повторяйте запрос.',
  agent_exists:'Есть незавершённое задание. Откройте «Агент», чтобы продолжить или очистить его.',
  invalid_source:'Проверьте HTTPS-адреса. Для исследования нужны от 2 до 5 разных страниц без параметров и якорей.',
  watch_paused:'Работа приостановлена. Возобновите её перед поиском.',
  search_failed:'Поиск не вернул пригодных результатов. Проверьте доступность движков и формат JSON в SearXNG.',
  storage_failed:'Не удалось прочитать или записать данные Core. Проверьте состояние хранилища в разделе «Система».',
  page_failed:'Не удалось прочитать страницу. Проверьте доступность и формат.',
  insufficient_sources:'Прочитано меньше двух страниц. Проверьте адреса и доступность источников.',
  invalid_evidence:'Не удалось подтвердить выводы цитатами. Проверьте фрагменты источников.',
  invalid_project:'Проверьте параметры действия, репозиторий и идентификатор узла.',
  terminal_failed:'Команда не завершилась успешно. Проверьте код выхода и вывод в ходе работы.',
  project_failed:'Проверьте путь, параметры и состояние проекта. Перед повтором проверьте результат.',
  invalid_profile:'Проверьте роль, инструкцию и лимиты специалиста. Размер ответа не должен превышать лимит модели.',
  profile_busy:'Профиль занят. Сначала завершите или остановите его задания.',
  profile_duplicate:'Эта роль уже есть. Укажите другое название.',profile_limit:'Можно сохранить до 16 профилей.',
  profile_full:'Очередь специалиста заполнена. Освободите место или выберите другого исполнителя.',
  invalid_route:'Выберите от одного до шести разных специалистов.',
  invalid_handoff:'Откройте завершённое задание и проверьте текст для передачи.',
  invalid_plan:'Проверьте размер цели и инструкций. Если модель вернула некорректный план или оценку, уточните задачу.',
  revision_failed:'Координатор отклонил ответ и после доработки. Проверьте замечания перед новым запуском.',
  invalid_background:'Для фоновой работы выберите локальную модель и подтвердите запуск.',
  invalid_schedule:'Проверьте время, интервал и число запусков.',invalid_dependency:'Выберите до восьми разных заданий из очереди.',
  queue_full:'Очередь заполнена. Дождитесь завершения работы или остановите ненужные задания.',job_referenced:'Сначала удалите зависимые задания.',
  agent_interrupted:'Работа прервана. Автоматического повтора не будет.',dependency_failed:'Предыдущее задание не завершилось успешно.',
  project_unknown:'Связь с исполнителем прервалась. Проверьте результат, прежде чем повторить действие.',
  project_offline:'Исполнитель проекта недоступен. Проверьте сервис project.',
  node_busy:'На узле есть незавершённый запрос. Проверьте очередь узла.',
  node_denied:'Узел или операция не разрешены.',node_offline:'Нет связи с узлом.',node_timeout:'Узел не ответил вовремя.',
  session_stale:'Диалог изменён или удалён в другой вкладке. Откройте его заново.',
  sessions_full:'Недостаточно места в истории. Начните новый диалог или удалите ненужные беседы.',
  session_storage:'Не удалось открыть историю. Проверьте место на диске и права панели.',
  team_exists:'Сначала завершите текущую команду.',team_failed:'Не удалось получить ответ команды.',
  skill_changed:'Инструкция изменилась. Выберите навык заново.',tool_budget:'Исчерпан лимит вызовов. Увеличьте его в разделе «Система».',
  stale_review:'Подтверждение устарело. Откройте проверку заново.',local_only:'Сетевой доступ запрещён политикой Core.',
  no_tools:'Сервер не предоставил инструменты.',remote_failed:'Проверьте HTTPS-адрес, доступ и протокол MCP.',
  extension_failed:'Проверьте источник, формат и доступность исполнителя.',invalid_extension:'Проверьте имя, адрес и параметры расширения.',
  invalid_skill_metadata:'Ожидается заголовок с name и description. Для текста без заголовка задайте имя.',
  budget_exhausted:'Проверьте лимит ответа для этого запроса и общий лимит токенов в разделе «Система».',
  skill_too_large:'Инструкция превышает лимит Core.',provider_changed:'Настройки модели изменились. Откройте раздел «Модели» заново.',denied:'Проверьте пароль, код и права доступа.',password_length:'Пароль должен содержать от 12 до 256 символов.',rate_limited:'Слишком много попыток. Подождите минуту.',busy:'Дождитесь окончания операции.',invalid_provider:'Проверьте адрес, ключ, модели и лимиты. При смене адреса нужен новый ключ.',provider_failed:'Провайдер не вернул полный ответ. Проверьте адрес, модель и доступ.',public_required:'Разрешите передачу публичных сообщений в настройках модели.',core_unavailable:'Core не ответил. Проверьте состояние сервера.',stream_interrupted:'Ответ прерван. Проверьте расход токенов.',invalid_prompt:'Отправьте непустой текст до 32 КиБ.'};
const explain=e=>messages[e.message]||'Операция не выполнена: '+e.message;
async function api(op,data={},delta){
  const response=await fetch('/api',{method:'POST',headers:{'Content-Type':'application/json','X-Panel':'1'},body:JSON.stringify({op,data})});
  if(response.status===401){location.reload();throw Error('login_required')}
  const reader=response.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer='';
  while(true){
    const {value,done}=await reader.read();buffer+=value||'';
    const lines=buffer.split('\n');buffer=done?'':lines.pop();
    for(const line of lines){
      if(!line)continue;
      const msg=JSON.parse(line);
      if(msg.error)throw Error(msg.error);
      if('ok' in msg)return msg.ok;
      if('delta' in msg && delta)delta(msg.delta);
    }
    if(done)throw Error('stream_interrupted');
  }
}
const helpers={api,el,icon,toast,confirmAction:async msg=>window.confirm(msg)};
function login(){
  const setup=session.setup;
  const password=input('password','password');password.autocomplete=setup?'new-password':'current-password';password.minLength=12;
  const code=input('code');code.required=false;code.inputMode='numeric';code.autocomplete='one-time-code';
  const enter=el('button',{className:'primary',id:'enter'},setup?'Создать аккаунт':'Войти');
  const form=el('form',{className:'panel stack'},brand(),el('h1',{},setup?'Настройка владельца':'Вход в панель'),
    setup?muted('Скопируйте одноразовый код из файла invite на сервере.'):null,
    setup?field('Код установки',input('invite','password')):null,
    field(setup?'Новый пароль · от 12 символов':'Пароль',password),setup?null:field('Код 2FA, если включён',code),enter);
  form.onsubmit=async e=>{
    e.preventDefault();enter.disabled=true;
    try{
      session=await api(setup?'setup':'login',{password:password.value,invite:$('invite')?.value.trim(),code:code.value.trim()});
      await mount(setup&&session.active);
    }
    catch(e){toast(explain(e));enter.disabled=false}
  };
  $('root').replaceChildren(div('auth',form));
}
let sidebar;
async function mount(firstRun=false){
  sidebar=navigation({el,div,button,icon,api,go,pages,explain});
  const {aside,menu,backdrop,dialog}=sidebar;
  const refreshContext=()=>$('chat-context')?.refresh();
  dialog.addEventListener('close',refreshContext);
  window.addEventListener('focus',refreshContext);
  const head=el('header',{className:'row spread'},row(menu,el('h1',{id:'title'})),el('span',{id:'mode',className:'pill'}));
  const view=div('stack');view.id='content';
  $('root').replaceChildren(el('div',{id:'shell'},aside,backdrop,el('main',{},head,view),dialog));
  const start=button(pages.welcome[0],()=>go('welcome'),'ghost');
  start.id='welcome-start';
  dialog.querySelector('.settings-footer').prepend(start);
  try{await go(firstRun?'welcome':'chat')}
  finally{sidebar.enable();alerts({api,toast},sidebar)}
}
function ready(){return config?.configured && !config.blocked && config.allow_public && (config.kind==='local'||config.has_key)}
function mode(){return config?.kind==='local'?'Локальная':config?.kind==='anthropic'?'Anthropic':'OpenAI API'}
const extensions=extensionUI({api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain});
async function go(key,link){
  if(pending)return toast('Дождитесь ответа перед переходом.');
  const switchingChat=section==='chat'&&key==='chat'&&link!==undefined;
  clearInterval(refresh);section=key;
  sidebar.enter(key);
  $('title').textContent=key==='experience'?'Разбор задания':pages[key][0];
  const view=div('stack');view.id='content';view.setAttribute('aria-busy','true');$('content').replaceWith(view);
  window.scrollTo(0,0);
  try{
    const render={research:renderResearch,agent:renderAgent,team:renderTeam,specialists:renderSpecialists,plans:renderPlans,experience:renderExperience}[key];
    if(key==='welcome'||key==='models'||(key==='chat'&&!switchingChat)||render){
      const current=await api('provider');
      if(!view.isConnected)return;
      config=current;
    }
    $('mode').classList.toggle('off',!ready());
    $('mode').replaceChildren(div('dot'),ready()?mode():'Модель не активна');
    if(key==='home')await home(view);
    else if(key==='welcome')welcome(view,link);
    else if(key==='models')models(view);
    else if(key==='chat')await chat(view,link);
    else if(render){
      $('toast').hidden=true;
      await render(view,{api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,config},link);
    }
    else if(key==='extensions')await extensions.render(view,link);
    else if(key==='jobs')await renderJobs(view,{api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,config},link);
    else if(key==='project')await renderProject(view,{api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,approval:extensions.approval});
    else if(key==='voice'){
      await renderVoice(view,helpers);
      const state=await api('speech.status');
      if(state.installing)view.prepend(div('notice','Идёт установка. Откройте раздел ещё раз через несколько минут.'));
      else if(state.available){
        const link=(title,href)=>el('a',{href,target:'_blank',rel:'noreferrer',className:'accent'},title);
        const install=button('Установить модели',async()=>{
          if(!confirm('Скачать на сервер Parakeet Ultra, Silero VAD и Supertonic 3? Подтвердите, что вы ознакомились с лицензиями и принимаете их условия.'))return;
          install.disabled=true;install.textContent='Загрузка и проверка…';
          try{
            await api('speech.install',{accept:'parakeet-silero-supertonic3'});
            toast('Модели установлены');if(view.isConnected)await go('voice');
          }catch(e){
            toast(messages[e.message]||'Проверьте доступ к источникам и свободное место. Существующие модели не заменяются.');
            install.disabled=e.message==='local_only';install.textContent='Установить модели';
          }
        },'primary');
        view.prepend(panel(h('Установка голосовых моделей'),muted('Понадобится 2 ГиБ свободного места. Загрузка с Hugging Face и GitHub. Озвученные ответы — синтетическая речь.'),row(
          link('Parakeet Ultra · CC BY 4.0','https://huggingface.co/handy-computer/parakeet-ultra-gguf'),
          link('Silero · MIT','https://github.com/snakers4/silero-vad/blob/5cd7945676eb32225748052e2e6a0580e4686a08/LICENSE'),
          link('Supertonic 3 · Open RAIL-M','https://huggingface.co/supertone-oss-archive/supertonic-3/blob/aafc6e32416a594460b32413efc49d7fe4ce6d46/LICENSE')),row(install)));
      }
    }
    else if(key==='security')await security(view);
    else await renderControls(key,view,helpers);
  }catch(e){view.replaceChildren(div('panel stack',div('failure',explain(e)),button('Повторить',()=>go(key))))}
  finally{view.removeAttribute('aria-busy')}
}
function welcome(view,step){
  const guide=el('section',{id:'welcome',className:'stack'});
  view.append(guide);
  if(step==='next'){
    guide.append(panel(div('accent','Шаг 2 из 2 · По желанию'),h('Что настроить ещё?'),
      muted('В «Автономности» выберите, когда JARVIS должен спрашивать разрешение. В Telegram можно подключить бота и выбрать уведомления.'),
      row(button('Автономность',()=>$('autonomy').click()),button('Telegram',async()=>{
        await go('security');$('telegram')?.scrollIntoView();
      })),
      row(button('Завершить и открыть чат',()=>go('chat'),'primary'))));
    return;
  }
  const next=()=>go('welcome','next');
  const connect=button(ready()?'Изменить подключение':'Подключить модель',()=>{
    guide.replaceChildren(div('accent','Шаг 1 из 2 · Подключение'));
    models(guide,next);
    $('kind').focus();
  },'primary');
  guide.append(div('panel hero',orbit(),stack(div('accent','Шаг 1 из 2'),h('Добро пожаловать в JARVIS'),
    muted('Для ответов в чате выберите основную модель T2 из каталога API или введите её ID. Подключение можно отложить до первого разговора.'),
    row(connect,button('Пропустить',next)))));
}
function models(view,next){
  const c=config,kind=select('kind',{openai:'OpenAI-совместимый',anthropic:'Anthropic Messages',local:'Локальный сервер'});
  kind.value=c.kind;
  const url=input('endpoint','url',c.base_url),key=input('key','password');key.required=false;key.autocomplete='new-password';
  const ids=['t1','t2','t3'].map(id=>input(id,'text',c.models[id]));
  const choices=ids.map(node=>{
    const menu=el('select',{id:node.id+'-choices',hidden:true});
    menu.setAttribute('aria-label',`Выбрать модель ${node.id.toUpperCase()} из API`);
    menu.onchange=()=>{
      if(menu.value){node.value=menu.value;node.dispatchEvent(new Event('input'))}
      else node.focus();
    };
    node.addEventListener('input',()=>{menu.value=node.value;if(menu.selectedIndex<0)menu.selectedIndex=0});
    return menu;
  });
  const status=el('div',{id:'catalog-status',className:'muted'});
  status.setAttribute('role','status');
  let generation=0;
  function clearCatalog(){
    generation++;status.textContent='';
    for(const menu of choices){menu.hidden=true;menu.replaceChildren()}
  }
  for(const node of [key,url])node.addEventListener('input',clearCatalog);
  const load=button('Загрузить модели из API',async()=>{
    if(!url.reportValidity()||!key.reportValidity())return;
    clearCatalog();const current=generation;
    const query={kind:kind.value,base_url:url.value.trim()};
    if(key.value&&kind.value!=='local')query.key=key.value;
    load.disabled=submit.disabled=true;status.textContent='Получаю список моделей…';
    try{
      const names=await api('provider_models',query);
      if(current!==generation||!view.isConnected)return;
      if(!names.length){status.textContent='Нет доступных моделей. Введите ID вручную.';return}
      for(const [i,menu] of choices.entries()){
        menu.append(new Option('Выбрать из списка…',''),...names.map(name=>new Option(name,name)));
        if(names.includes(ids[i].value))menu.value=ids[i].value;
        menu.hidden=false;
      }
      status.textContent=`Моделей в списке: ${names.length}. Выберите из списка или введите ID вручную.`;
    }catch(e){
      if(current===generation)status.textContent=e.message==='provider_failed'?
        'Не удалось получить список. Проверьте адрес и ключ или введите ID вручную.':explain(e);
    }finally{load.disabled=submit.disabled=false}
  });
  load.id='load-models';
  const limit=input('limit','number',c.limit),out=input('output','number',c.max_output);
  limit.min=out.min=1;out.max=32768;limit.readOnly=!!c.limit_locked;
  const allow=el('input',{type:'checkbox',checked:c.allow_public});
  const keyRow=field('Ключ API',key),consent=el('label',{className:'check'},allow,'Разрешаю отправлять публичные сообщения в облако.');
  const gentle=el('input',{id:'gentle',type:'checkbox',autocomplete:'off',checked:!!c.gentle});
  const ask=el('input',{id:'confirm-cloud',type:'checkbox',autocomplete:'off',checked:!c.direct_send});
  const prompt=el('label',{className:'check'},ask,'Спрашивать перед отправкой в облако');
  const warning=muted('Enter и кнопка отправки сразу передадут текст как публичный. Для агента добавятся описания поиска заметок, списка задач и настроенного веб-поиска. Фоновые запросы могут быть платными. Перед отправкой результатов JARVIS спросит отдельно.');
  allow.onchange=ask.onchange=update;
  for(const node of [...ids,key])node.oninput=()=>{ask.checked=true;update()};
  const note=muted('');
  function update(){
    const local=kind.value==='local',same=c.kind===kind.value&&c.base_url===url.value;
    keyRow.hidden=consent.hidden=prompt.hidden=local;
    ask.disabled=local||!allow.checked;
    if(ask.disabled)ask.checked=true;
    warning.hidden=ask.checked;
    for(const id of [ids[0],ids[2]]){
      id.required=local;id.placeholder=local?'':'Как T2';
    }
    key.placeholder=c.has_key&&same?'Ключ сохранён · оставьте пустым, чтобы не менять':'Введите новый ключ';
    key.required=!local&&(!same||!c.has_key);
    note.textContent=local?'Нужен сервер с API /v1/chat/completions на 127.0.0.1 в той же сетевой среде.':'Укажите базовый HTTPS-адрес без конечной косой черты. Ключ хранится на сервере и привязан к этому адресу.';
  }
  kind.onchange=()=>{
    clearCatalog();key.value='';allow.checked=false;
    url.value=kind.value===c.kind?c.base_url:{openai:'https://api.openai.com/v1',anthropic:'https://api.anthropic.com/v1',local:'http://127.0.0.1:8080/v1'}[kind.value];
    for(const id of ids)id.value=kind.value===c.kind?c.models[id.id]:'';
    update();
  };url.oninput=()=>{key.value='';allow.checked=false;update()};update();
  const ollama=button('Ollama из комплекта',()=>{
    kind.value='local';kind.onchange();url.value='http://127.0.0.1:11434/v1';
    for(const id of ids)id.value='jarvis-tools:latest';
    update();note.textContent='Для запущенной Ollama из комплекта JARVIS. Проверьте лимиты и сохраните настройки.';
  });
  ollama.id='ollama-preset';
  const submit=el('button',{id:'save',className:'primary'},next?'Сохранить и продолжить':'Сохранить и открыть чат');
  const cancel=next?button('Пропустить без сохранения',next,'ghost'):button('Отменить изменения',()=>go('models'),'ghost');
  const form=el('form',{className:'stack models'},
    div('panel stack',div('row spread',h('Подключение'),ollama),div('two',field('Провайдер',kind),field('Базовый адрес API',url)),keyRow,note),
    panel(div('row spread',h('Модели по уровню задачи'),load),muted('Запросит список по указанному адресу без отправки сообщений и сохранения настроек.'),status,div('three',...ids.map((node,i)=>div('',field(['T1 · Быстрые ответы','T2 · Основная модель','T3 · Сложные задачи'][i],node),choices[i]))),muted('Если модель одна, заполните только T2. Для простых фоновых задач укажите другую модель в T1 и включите её в «Автономности».')),
    panel(h('Расход и приватность'),div('two',field('Общий лимит токенов',limit),field('Максимум на ответ',out)),muted(c.limit_locked?'Общий лимит задаётся в разделе «Система».':'Первый запрос закрепит общий лимит в Core. Затем его можно изменить в разделе «Система».'),
    el('label',{className:'check'},gentle,'Щадящий режим учёта токенов'),
    muted('Если связь оборвётся или API не пришлёт расход, в лимите останется весь резерв. Чат не заблокируется, запрос не повторится. Реальный расход может отличаться.'),consent,prompt,warning,
    row(submit,cancel)));
  form.onsubmit=async e=>{
    e.preventDefault();submit.disabled=cancel.disabled=true;
    const data={kind:kind.value,base_url:url.value.trim(),models:Object.fromEntries(ids.map(i=>[i.id,i.value.trim()||(kind.value==='local'?'':ids[1].value.trim())])),limit:+limit.value,max_output:+out.value,allow_public:kind.value==='local'||allow.checked};
    if(gentle.checked)data.gentle=true;
    if(!ask.checked&&allow.checked&&kind.value!=='local')data.direct_send=true;
    if(key.value&&kind.value!=='local')data.key=key.value;
    try{
      config=await api('save_provider',data);key.value='';
      if(view.isConnected)await (next?next():go('chat',{id:null}));
    }
    catch(e){toast(explain(e))}finally{submit.disabled=cancel.disabled=false}
  };view.append(form);
}
async function chat(view,requested){
  const ui={api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain,config,sidebar};
  const thread=div('thread');
  // Private recall is a local answer, never a provider turn or an implicit draft.
  async function recall(input,send,temporary){
    const text=input.value.trim();
    const query=text.replace(/\s+/g,' ').replace(/^(?:пожалуйста|please),? /i,'')
      .replace(/^напомни(?: мне)?(?:, | (?=какие (?:у меня|мои) ))/i,'')
      .replace(/^какие мои /i,'мои ').replace(/^напомни мне /i,'напомни ')
      .replace(/^(что (?:ты )?знаешь) про меня/i,'$1 обо мне')
      .replace(/^remind me (?:of |about )?my /i,'my ')
      .replace(/^what is next for /i,"what's next for ")
      .replace(/^(что дальше|какой следующий шаг) (?:для|в) /i,'$1 по ');
    const ru=/^(?:что (?:ты )?помнишь|что (?:ты )?знаешь (?:обо мне|о моих)|на ч[её]м (?:мы )?остановились|что мы (?:решили|обсуждали)|(?:какие у меня|мои) (?:цели|проекты|предпочтения|интересы)|напомни (?:мои|на ч[её]м|что мы))(?:\s|[?.!,]|$)/i;
    const en=/^(?:what do you remember|what do you know about (?:me|my)|where did we leave off|what did we (?:decide|discuss)|(?:what are )?my (?:goals|preferences|projects|interests))\b/i;
    const next=/^(?:что у меня (?:дальше|в работе)(?:[?.!]| |$)|(?:что дальше|какой следующий шаг) по \S|what['’]s next for \S)/i;
    if(!ru.test(query)&&!en.test(query)&&!next.test(query))return false;
    if(temporary?.checked){toast('Память недоступна во временном чате. Откройте сохранённый чат.');return true}
    pending=true;
    if(send)send.disabled=true;
    try{
      const notes=await api('watch.context',{text:query});
      if(!input.isConnected||temporary?.checked||input.value.trim()!==text)return true;
      thread.querySelector('.empty')?.remove();
      const answer=div('reply',muted('JARVIS · Память на сервере'));
      if(notes.length)answer.append(recalled(notes));
      else answer.append(div('bubble','В доступной памяти совпадений нет. Учитывать сохранённые чаты можно в настройках наблюдения.'));
      input.value='';
      thread.append(div('bubble mine',text),answer);
      answer.scrollIntoView({block:'nearest'});
    }catch(e){toast(explain(e))}
    finally{pending=false;if(send)send.disabled=false}
    return true;
  }
  function recalled(notes){
    const box=div('stack recalled');
    for(const note of notes){
      const open=button(note.topic,()=>go('chat',{id:note.chat}),'ghost');
      open.title='Открыть исходный чат';
      box.append(div('memory-source',open,div('bubble',note.summary)));
    }
    return box;
  }
  async function watch(input,send){
    const text=input.value;
    const match=text.trim().match(/^(?:\/watch|\/наблюдение|следи за|отслеживай|наблюдай за|мониторь)(?:\s+|$)([\s\S]*)/i);
    if(match){sidebar.watch(match[1]);return true}
    // Only the local parser decides whether this is a refusal.
    const ru=/(?:^|\s)(?:не\s*интерес|не\s+(?:следи|отслеживай|наблюдай|мониторь|показывай|предлагай|хочу\s+видеть|сообщай)|перестань\s+(?:следить|отслеживать|показывать)|останови\s+наблюдение|забудь\s+)/i;
    const en=/\b(?:(?:not|no\s+longer)\s+interest|(?:stop|quit)\s+(?:track|follow|show|watch)|(?:do\s+not|don['’]t)\s+(?:track|follow|show|want\s+to\s+(?:see|follow|hear))|forget\s+)/i;
    if(!ru.test(text)&&!en.test(text))return false;
    pending=true;
    if(send)send.disabled=true;
    try{
      let result=await api('watch.decline',{text});
      if(result.status==='ignored'){
        if(!input.isConnected||input.value!==text)return true;
        // Review an unresolved owner request, not a quotation inside another task.
        const request=text.trim().replace(/\s+/g,' ').replace(/^(?:пожалуйста|please),? /i,'')
          .replace(/^(?:мне|меня|я|i(?: am|['’]m)?) /i,'').replace(/^(?:уже|больше) /i,'');
        const trailingRefusal=/ (?:(?:мне|меня) (?:(?:уже|больше) )?не ?интерес(?:ен|на|но|ны|ует|уют)|no longer interests? me)[.!]*$/i;
        return send&&(request.search(ru)===0||request.search(en)===0||trailingRefusal.test(request))?'review':false;
      }
      if(result.status==='confirm'){
        const {id,revision,topic,pending:count}=result;
        if(!input.isConnected||input.value!==text)return true;
        if(!confirm(`Остановить наблюдение «${topic}» и удалить отложенные сообщения (${count})?`))return true;
        result=await api('watch.decline',{text,id,revision});
      }
      if(result.status==='stopped'){
        if(input.value===text)input.value='';
        toast(`Больше не слежу за темой «${result.topic}».`);
      }else{
        toast('Выберите наблюдение, которое нужно остановить.');
        sidebar.watch();
      }
    }catch(e){toast(explain(e))}
    finally{pending=false;if(send)send.disabled=false}
    return true;
  }
  if(!ready()){
    const saved=await sessions(ui,null,null,requested);
    if(!view.isConnected)return;
    sidebar.tools.append(h('Текущий чат'),saved.bar);view.append(thread);
    prepared(ui,saved,view);
    saved.render(thread,display);
    const reason=config?.blocked?'На сервере включён локальный режим.':config?.configured?'Выберите модель и разрешите отправку публичных сообщений.':'Подключите провайдера для первого сообщения.';
    const command=el('textarea',{placeholder:'Подключи MCP https://example.org/mcp',id:'draft',rows:2});
    observe(view,saved,ui,display,()=>false);
    const run=async()=>{if(pending||await watch(command)||await recall(command))return;const link=intent(command.value);if(link)go('extensions',link);else toast(reason)};
    command.onkeydown=e=>{if(e.key==='Enter'&&!e.shiftKey){e.preventDefault();run()}};
    view.append(div('empty',orbit(),h('Настройте JARVIS'),muted(reason),muted('Откройте «Настройки» → «Модели».'),
      el('details',{},el('summary',{},'Память, наблюдения и расширения без модели'),command,row(button('Открыть проверку',run)))));return;
  }
  const draft=el('textarea',{id:'draft',rows:3,placeholder:'Напишите сообщение…',ariaLabel:'Сообщение'});
  const tier=select('tier',Object.fromEntries(Object.entries(config.models).map(([id,name])=>[id,`${id.toUpperCase()} · ${name}`])));
  const autoTier=config.kind!=='local'&&config.models.t1!==config.models.t2;
  if(autoTier)tier.prepend(el('option',{value:'auto'},'Авто · T2 или T1 по настройкам'));
  tier.ariaLabel='Модель';tier.value=autoTier?'auto':'t2';
  const saved=await sessions(ui,draft,tier,requested);
  if(!view.isConnected)return;
  function track(area,ids,seq){
    const {id}=saved.key();
    area.replaceChildren(muted('Ищу в интернете. Можно отправить следующее сообщение.'));
    monitor(ui,area,ids,async()=>{
      const chat=await api('session.page',{id});
      if(!area.isConnected||saved.key().id!==id)return;
      if(chat.revision>saved.key().revision)saved.commit(chat);
      const turn=chat.turns[seq-(chat.before||1)];
      area.replaceChildren(div('bubble',turn?.reply||'Результат сохранён в истории чата.'));
      if(area===thread.lastElementChild)area.scrollIntoView({block:'nearest'});
    });
  }
  function display(turn,target=thread,seq){
    if(turn.source){target.append(notice(ui,turn));return}
    const mine=div('bubble mine',turn.text),reply=div('bubble'),meta=row(muted(turn.model));
    const info=el('details',{className:'turn-info'},el('summary',{ariaLabel:'Сведения об ответе',title:'Модель, расход токенов и озвучивание'},'JARVIS'),meta);
    const answer=div('reply',info,reply);
    target.append(mine,answer);
    if(turn.related?.length)answer.append(el('details',{className:'memory-links'},
      el('summary',{},'Из прошлых обсуждений'),recalled(turn.related)));
    if(turn.jobs){
      if(turn.model==='JARVIS / web_search'){track(answer,turn.jobs,seq);return}
      reply.textContent='Работаю над поручением…';
      return;
    }
    function draw(){
      if(turn.failed&&turn.related===null){
        mine.textContent=turn.text;
        answer.querySelector('.memory-links')?.remove();
      }
      reply.textContent=turn.reply||'…';
      if(turn.failed)reply.append(div('failure',turn.failed));
      else if(turn.tokens!=null)meta.append(muted(`${fmt(turn.tokens)} токенов${turn.estimated?' · оценка':''}`),speakButton(turn.reply,helpers));
    }
    draw();return draw;
  }
  const empty=div('empty',orbit(),h('Чем помочь?'));
  if(!saved.turns.length)thread.append(empty);else saved.render(thread,display);
  const send=button('',()=>submit(),'primary');send.id='send';send.ariaLabel=send.title='Отправить';send.append(icon('M12 20V4m-7 7 7-7 7 7'));
  const cloud=config.kind!=='local';
  if(cloud&&config.direct_send){
    draft.placeholder='Публичное сообщение в облако';
    send.ariaLabel=send.title='Отправить в облако без подтверждения';
  }
  const mic=micButton(draft,helpers),tools=extensions.composer(draft);
  const plain=el('input',{id:'text-only',type:'checkbox',autocomplete:'off'});
  const basic=el('label',{className:'check'},plain,'Только текст, без инструментов');
  const {temporary}=saved;
  const agentMode=()=>!temporary.checked&&!plain.checked&&!tools.selection().length;
  plain.onchange=()=>{tools.consume();tools.toggle.disabled=plain.checked};
  sidebar.tools.append(h('Текущий чат'),saved.bar,field('Модель',tier),basic,saved.context,tools.toggle,tools.sheet);
  prepared(ui,saved,view);
  let working=false,offer;
  observe(view,saved,ui,display,()=>pending||working||!!offer?.isConnected);
  function interactiveTurn(state,turn,draw){
    composer.hidden=working=send.disabled=true;
    followCloud(ui,thread,state,saved,turn,draw,()=>{composer.hidden=working=send.disabled=false});
  }
  function follow(ids){
    composer.hidden=working=send.disabled=true;
    const area=stack();thread.append(area);
    monitor(ui,area,ids,async()=>{
      if(!area.isConnected)return;
      const chat=await api('session.page',{id:saved.key().id});
      if(!area.isConnected)return;
      saved.commit(chat);
      saved.render(thread,display);
      composer.hidden=working=send.disabled=false;
      thread.lastElementChild?.scrollIntoView({block:'nearest'});
    });
  }

  draft.onkeydown=e=>{if(e.key==='Enter'&&!e.shiftKey&&!e.isComposing){e.preventDefault();submit()}};
  async function submit(withContext=false){
    if(pending||working||withContext&&!agentMode())return;
    if(!draft.value.trim()){
      if(withContext){draft.focus();toast('Напишите сообщение, чтобы найти похожие обсуждения.')}
      return;
    }
    if((withContext||!agentMode())&&/^\/(?:модул|запусти|удали модуль)/i.test(draft.value.trim())){
      toast('Откройте обычный сохранённый чат без вложений и контекста. Команда не отправлена.');return;
    }
    if(!withContext&&agentMode()){
      const before=draft.value;
      pending=send.disabled=true;saved.busy(true);
      try{if(await guide(ui,thread,draft,saved,track)||!view.isConnected||draft.value!==before)return}
      catch(e){return toast(explain(e))}
      finally{pending=send.disabled=false;saved.busy(false)}
    }
    const watchResult=!withContext&&await watch(draft,send);
    if(watchResult===true)return;
    if(await recall(draft,send,temporary))return;
    const command=!withContext&&draft.value.trim().match(/^\/(team|команда|agent|агент|research|исследование)(?:\s+|$)/i);
    if(command){
      const page=/research|исследование/i.test(command[1])?'research':/agent|агент/i.test(command[1])?'agent':'team';
      return go(page,draft.value.trim().slice(command[0].length));
    }
    const link=!withContext&&intent(draft.value);if(link)return go('extensions',link);
    if(!cloud&&/(?:запусти|создай|используй|подключи|поручи|привлеки|делегируй|распредели|раздай|собери|use|spawn|delegate).{0,70}(?:с[ау]багент|команд[ауе] агент|агентам|между агент|нескольк.{1,4} агент|subagents?)/i.test(draft.value))return go('team',draft.value);
    const text=draft.value;
    const selected=tools.selection(),choice=tier.value,isTemporary=temporary.checked,textOnly=plain.checked;
    const useAgent=agentMode();
    let consent;
    if(cloud){
      pending=send.disabled=true;
      try{consent=await confirmCloud(ui,view,text,choice,useAgent,selected,{withContext,reviewDecline:watchResult==='review',session:saved.key()})}
      catch(e){return toast(explain(e))}
      finally{pending=send.disabled=false}
      if(!consent||!view.isConnected||draft.value!==text||tier.value!==choice||selected!==tools.selection()||
        textOnly!==plain.checked||isTemporary!==temporary.checked)return;
    }
    const selectedTier=cloud?consent.tier:tier.value;
    const turn={text:consent?.text??text,model:config.models[selectedTier],reply:'',related:consent?.related};
    const selection=saved.request(),manual=tools.consume();
    if(selected.length)$('chat-context')?.refresh();
    const automatic=!cloud&&useAgent;
    const interactive=cloud&&useAgent;
    offer?.remove();
    empty.remove();draft.value='';
    pending=send.disabled=tier.disabled=mic.disabled=true;saved.busy(true);
    const draw=display(turn);window.scrollTo(0,document.body.scrollHeight);
    try{
      const request={tier:selectedTier,text:turn.text,class:'public',destination:{kind:config.kind,base_url:config.base_url,model:turn.model}};
      if(consent?.direct)request.direct_send=true;
      if(interactive){
        if(consent.recall)request.recall=consent.recall;
        if(consent.prepared)request.prepared=consent.prepared;
        const {items:selected,background,revision}=consent;
        if(background){
          const started=await api('jobs.cloud',{...request,session:selection,selected,background,revision});
          saved.commit(started.session);
          turn.reply='Работаю над поручением…';turn.tokens=null;draw();
          follow(started.ids);return;
        }
        const state=await api('agent.chat',{...request,session:selection,selected,autonomous:true});
        interactiveTurn(state,turn,draw);
        return;
      }
      const answer=await api('chat',{...request,...manual,...(automatic?{assistant:true,autonomous:true}:{}),...(selection?{session:selection}:{})},delta=>{
        const bottom=window.scrollY+innerHeight>=document.body.scrollHeight-140;
        turn.reply+=delta;draw();if(bottom)window.scrollTo(0,document.body.scrollHeight);
      });turn.tokens=answer.tokens;turn.estimated=answer.estimated;
      if(answer.session)saved.commit(answer.session);
      if(answer.unsaved)turn.failed='Ответ получен, но не сохранён. Проверьте место на диске.';
      if(automatic&&answer.started){
        saved.commit(answer.started.session);
        turn.reply='Работаю над поручением…';turn.tokens=null;draw();
        follow(answer.started.ids);
      }else if(automatic&&answer.proposal){
        turn.reply='Предлагаю такой план:';turn.tokens=null;
        const area=offer=stack();thread.append(area);
        proposal(ui,area,answer.proposal,async urls=>{
          if(pending||!area.isConnected||saved.request()?.id!==selection.id)throw Error('stale_review');
          pending=send.disabled=true;saved.busy(true);
          try{
            const started=await api('jobs.start',{ticket:answer.proposal.ticket,class:'public',background:true,urls});
            saved.commit(started.session);area.remove();
            turn.reply='Работаю над поручением…';turn.tokens=null;draw();
            follow(started.ids);
          }finally{pending=false;send.disabled=working;saved.busy(false)}
        });
        area.scrollIntoView({block:'nearest'});
      }else if(answer.proposal){
        if(!turn.reply)turn.reply='Предложен вызов инструмента.';
        thread.append(extensions.approval(answer.proposal,draft));
        window.scrollTo(0,document.body.scrollHeight);
      }
    }catch(e){
      if((consent?.recall||consent?.prepared)&&['stale_review','session_stale'].includes(e.message)){
        turn.text=text;turn.related=null;
        $('chat-context')?.refresh();
      }
      turn.failed=explain(e);if(!turn.reply)turn.reply='Ответ не получен.';
      if((interactive||['busy','usage_pending','session_stale','stale_review'].includes(e.message))&&!draft.value)draft.value=text;
    }finally{pending=tier.disabled=mic.disabled=false;send.disabled=working;saved.busy(false);if(!working)draw();draft.focus({preventScroll:true})}
  }
  const composer=div('panel compose',draft,mic,send);
  view.append(div('chat',thread,composer));
  if(cloud){
    const context=button('Из прошлых чатов',()=>submit(true));
    context.id='chat-context';context.ariaHasPopup='dialog';context.hidden=true;
    context.prepend(icon('M3 4v6h6 M3 10a9 9 0 1 1 2 8 M12 7v5l3 2'));
    context.refresh=async()=>{
      if(!agentMode()){context.hidden=true;return}
      try{
        const {history}=await api('watch.focus');
        context.hidden=!history||!agentMode();
        if(!history){
          const review=view.querySelector('#cloud-confirm[open]');
          if(review?.querySelector('.memory-preview'))review.dispatchEvent(new Event('cancel',{cancelable:true}));
        }
      }catch{context.hidden=true}
    };
    temporary.addEventListener('change',context.refresh);
    draft.after(context);
    context.refresh();
  }
  if(saved.turns.at(-1)?.jobs&&saved.turns.at(-1).model!=='JARVIS / web_search')follow(saved.turns.at(-1).jobs);
  else if(cloud){
    const state=await api('agent.status');
    if(!view.isConnected)return;
    if(state&&'chat' in state&&['running','review','share'].includes(state.status)){
      if(state.chat===saved.key().id){
        empty.remove();
        const turn={text:state.goal,model:state.destination.model,reply:''};
        interactiveTurn(state,turn,display(turn));
      }else thread.append(row(button('Продолжить поручение в другом чате',()=>go('chat',{id:state.chat}))));
    }
  }
  if(!requested?.seq&&saved.turns.length&&view.isConnected)draft.scrollIntoView({block:'nearest'});
}
function metric(label,value,max,unit,path){
  const n=unit==='%'?value:value/2**30;
  return div('panel metric stack',div('row spread',muted(label),icon(path)),el('strong',{},`${fmt(+n.toFixed(1))} ${unit}`),
    div('track',el('progress',{value,max,ariaLabel:label})),div('subtle',unit==='%'?'Загрузка':`из ${fmt(+(max/2**30).toFixed(1))} ГиБ`));
}
async function home(view){
  const summary=await api('ctl.summary');
  const usage=summary.usage.inference,cap=usage.limit??config.limit;
  const metrics=div('three metrics'),status=div('muted');
  async function update(){
    const stats=await api('metrics');
    metrics.replaceChildren(metric('Процессор',stats.cpu,100,'%','M2 12h4l4-9 4 18 4-9h4'),
      metric('ОЗУ',...stats.memory,'ГиБ','M2 6h20v11H2z M6 9v4 M10 9v4 M14 9v4 M18 9v4 M5 17v2 M9 17v2 M13 17v2 M17 17v2'),
      metric('Диск занят',...stats.disk,'ГиБ',pages.memory[1]));
    status.textContent=stats.daemon?'Core на связи · исполнитель запущен':'Core на связи · исполнитель остановлен';
  }
  await update();if(!view.isConnected)return;
  refresh=setInterval(()=>update().catch(()=>{status.textContent='Нет связи с сервером';clearInterval(refresh)}),15000);
  const tasks=panel(div('row spread',h('Последние задачи'),button('Все задачи ›',()=>go('tasks'),'ghost')));
  for(const item of summary.tasks.slice(0,4))tasks.append(div('rule',kv(item.title,({new:'Новая',running:'В работе',queued:'В очереди',waiting_approval:'Ждёт решения',closed:'Закрыта',paused:'Пауза',cancelled:'Отменена'})[item.state]||item.state)));
  if(!summary.tasks.length){tasks.firstChild.lastChild.remove();tasks.append(muted('В очереди пока нет задач. Создайте первую задачу по плану исполнителя.'),row(button('Создать задачу',()=>go('tasks'))));}
  view.append(div('panel hero',orbit(),stack(h(ready()?'Модель настроена':'Подключите модель'),status,
    row(button(ready()?'Открыть чат':'Настроить',()=>go(ready()?'chat':'models'),'primary'),button('Диагностика',()=>go('system'))))),
    div('row spread',h('Ресурсы сервера'),muted('Обновление каждые 15 с')),metrics,
    div('two',panel(h('Расход токенов'),kv('Использовано',`${fmt(usage.used)} из ${fmt(cap)}`),div('track',el('progress',{value:usage.used,max:cap,ariaLabel:'Расход токенов'})),kv('Модель T2',config.models.t2),kv('Вызовы инструментов',summary.usage.tool.limit?`${summary.usage.tool.used} из ${summary.usage.tool.limit}`:'Отключены')),tasks));
}
function security(view){
  const pass=input('current','password'),code=input('otp'),next=input('next','password');pass.autocomplete='current-password';next.autocomplete='new-password';
  code.inputMode='numeric';code.autocomplete='one-time-code';
  const box=stack();
  const action=(title,op)=>button(title,async()=>{
    try{
      const result=await api(op,{password:pass.value,code:code.value.trim(),new:next.value});
      if(result.seed){
        box.replaceChildren(muted('Добавьте этот ключ в приложение для кодов TOTP. В течение 5 минут введите текущий код.'),el('code',{},result.seed),field('Код приложения',code),row(action('Подтвердить','otp.enable')));
      }else{session=result;toast('Настройки безопасности сохранены');await go('security')}
    }catch(e){toast(explain(e))}
  });
  const telegram=el('fieldset',{id:'telegram',className:'panel stack',ariaLabel:'Telegram'});
  view.append(panel(h('Защита аккаунта'),muted('Владелец · один активный сеанс. Повторный вход завершит предыдущий.'),
    field('Текущий пароль',pass),session.twofactor?field('Код приложения',code):null,
    row(div('pill',session.twofactor?'2FA включена':'2FA выключена'),session.twofactor?action('Отключить 2FA','otp.disable'):action('Настроить 2FA','otp.begin')),box,
    field('Новый пароль · от 12 символов',next),row(action('Сменить пароль','password'))),
    telegram,
    panel(h('Передача данных'),kv('Провайдер',config?.base_url||'Не настроен'),muted('Сохранённые чаты, фоновые задания и их результаты хранятся на сервере. История передаётся только локальной модели с вашего согласия. В режиме JARVIS она также видит доступные инструменты, имена специалистов и навыков.'),row(button('Настроить отправку',()=>go('models')))));
  return renderTelegram(telegram,{api,el,div,row,button,field,input,muted,go});
}
try{session=await (await fetch('/session')).json();if(session.active)await mount();else login()}
catch{ $('root').replaceChildren(div('auth',panel(h('Нет связи с сервером'),button('Повторить',()=>location.reload())))) }
