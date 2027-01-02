import {jobTime} from './agent.js';

const intervals={15:'Каждые 15 минут',60:'Каждый час',360:'Каждые 6 часов',1440:'Раз в сутки'};
const cadence={15:'раз в 15 минут',60:'раз в час',360:'раз в 6 часов',1440:'раз в сутки'};
const priorities={normal:'Обычный',high:'Высокий'};
const hours=Array.from({length:24},(_,i)=>String(i).padStart(2,'0')+':00');
const cloudCost='Один платный запрос на новые данные. До 8 запросов в сутки по UTC на все цели вместе.';
const searchPathError='Адрес SearXNG должен заканчиваться на /search.';
const goalMode='Для целей выберите «Самостоятельный» в разделе «Автономность» и сохраните настройки.';
const errors={
  provider_changed:'Изменились настройки автономности или модели. Проверьте «Автономность» и создайте цель с облачной оценкой заново.',
  analysis_failed:'Модель не смогла оценить изменения. Проверьте настройки и лимиты модели.',
  analysis_limit:'Достигнут суточный лимит облачных оценок. Он обновится в 00:00 UTC.',
  verify_failed:'Не удалось сверить изменения. Проверьте адрес второй страницы.',
  invalid_request:'Проверьте тему, адрес и фразы. Используйте только печатные символы.',
  invalid_source:'Нужен публичный HTTPS-адрес без логина, пароля, параметров и #.',
  stale_review:'Наблюдение изменилось. Сверьте данные перед повтором.',
  watch_limit:'Достигнут лимит наблюдений. Удалите ненужное, чтобы добавить новое.',
  watch_paused:'Проверки на паузе. Проверьте разделы «Автоматизация» и «Автономность».',
  interrupted:'Проверка прервалась. Следующая пройдёт по расписанию.',
  remote_failed:'Источник не ответил. Проверьте адрес и доступность сайта.'
};

function zone(offset){
  const minutes=Math.abs(offset);
  return `UTC${offset<0?'−':'+'}${Math.floor(minutes/60)}:${String(minutes%60).padStart(2,'0')}`;
}
function recipient({current,tier}){
  const name=current.kind==='openai'?'OpenAI API':'Anthropic API';
  return `${name} · ${current.base_url} · ${tier.toUpperCase()}: ${current.models[tier]}`;
}
function invalidAddress(input){
  return input.value&&(!input.validity.valid||!/^https:\/\/[^/@]+(?:\/|$)/i.test(input.value)||/[?#\\\s\p{C}]/u.test(input.value));
}

function cloudGrant({revision,current,background_t1}){
  return {revision,current,tier:background_t1?'t1':'t2',public:true};
}

export function renderWatch(view,{el,div,button,api,explain}){
  const error=code=>errors[code]||explain(Error(code));
  const field=(title,input)=>el('label',{},title,input);
  const input=(id,props={})=>el('input',{id:'watch-'+id,autocomplete:'off',...props});
  const select=(id,values)=>el('select',{id:'watch-'+id},
    ...Object.entries(values).map(([value,label])=>el('option',{value},label)));
  const box=id=>input(id,{type:'checkbox'});
  const check=(box,label,style='')=>el('label',{className:'check '+style},box,label);
  const topic=input('topic',{placeholder:'Например, релизы Atlas'});
  const source=select('source',{page:'Страница',search:'Поиск SearXNG'});
  const minutes=select('minutes',intervals);
  const url=input('url',{type:'url',spellcheck:false,dir:'ltr'}),address=el('span');
  const query=input('query'),searchField=field('Публичный запрос для SearXNG',query);
  const terms=el('textarea',{id:'watch-terms',rows:2,autocomplete:'off',placeholder:'Оставьте пустым для всех изменений'});
  const initiative=box('initiative'),goal=input('goal',{placeholder:'Например, выбрать стабильную версию Atlas'});
  const priority=select('priority',priorities),days=input('days',{type:'number',min:1,max:365,required:true});
  const digest=select('digest',hours),offset=-new Date().getTimezoneOffset();
  const verify=input('verify',{type:'url',spellcheck:false,dir:'ltr',placeholder:'https://example.org/notes'});
  const analysis=box('analysis'),modeHint=div('muted',goalMode);
  const analysisOption=check(analysis,'Оценивать изменения в облаке · платно');
  const options=div('stack watch-options',field('Цель · до 160 символов',goal),
    div('watch-fields',field('Приоритет',priority),field('Срок, дней',days),field('Сводка · '+zone(offset),digest)),
    div('muted','Часовой пояс фиксирован. Важное приходит сразу с 07:00 до 22:00, не чаще раза в час. Ночью ждёт утра. Обычные новости — в сводке, менее важные — в заметках. Изменения не по теме пропускаем.'),
    field('Вторая HTTPS-страница для сверки · необязательно',verify),
    analysisOption);
  const consent=box('consent'),preview=el('span');
  const verifyConsent=box('verify-consent'),verifyPreview=el('span');
  const cloudConsent=box('analysis-consent'),cloudPreview=el('span',{id:'watch-recipient'});
  const second=check(verifyConsent,verifyPreview,'watch-grant');
  const cloud=check(cloudConsent,cloudPreview,'watch-grant');
  const save=button('Начать наблюдение',()=>change('add',proposal),'primary');
  const issue=el('span',{className:'warn',role:'status'});
  const form=el('fieldset',{className:'watch-form stack'},
    div('watch-fields',field('Тема',topic),field('Источник',source),field('Частота',minutes)),
    field(address,url),searchField,
    field('Любая из фраз · до 8, по одной в строке',terms),
    check(initiative,'Задать цель, срок и время сводки','watch-mode'),modeHint,options,
    check(consent,preview,'watch-consent'),second,cloud,
    div('row spread',issue,save));
  const editor=el('details',{},el('summary',{},'Новое наблюдение'),form);
  const notice=div('warn','Чтобы начать или возобновить наблюдение, смените режим «Всегда спрашивать» в разделе «Автономность».');
  notice.hidden=true;
  const list=el('fieldset',{className:'watch-list stack',hidden:true});
  const status=el('div',{role:'alert',className:'failure'});
  const health=el('div',{id:'watch-health',className:'muted'});
  const focusTitle=el('summary',{},'Автоматическое наблюдение');
  const focusForm=el('fieldset',{className:'stack watch-options',disabled:true});
  const focus=el('details',{id:'watch-focus'},focusTitle,focusForm);
  const learn=box('learn'),topics=div('stack'),profileStatus=el('div',{role:'alert',className:'failure'});
  const profile=el('fieldset',{className:'stack watch-options',disabled:true},
    check(learn,'Изучать интересы','watch-mode'),
    div('muted','Повторные упоминания учитываются 30 дней. Явные предпочтения и отказы сохраняются дольше. Старые чаты можно подключить в «Автоматическом наблюдении».'),
    div('muted','При выключении удаляются профиль и автоматические наблюдения. Ручные правила остаются.'),topics);
  const profileTitle=el('summary',{},'Интересы из чатов');
  const interests=el('details',{id:'watch-interests'},profileTitle,profile);
  view.append(div('muted','Первую проверку JARVIS проведёт без уведомления. Об изменениях напишет в чат «Наблюдение».'),
    health,focus,interests,profileStatus,notice,editor,status,list,
    div('muted rule','При изменении настроек автономности ручные наблюдения встанут на паузу. Для автоматического поиска понадобится новое разрешение.'));

  let hourlyPrefs,policy,review=true,busy=false,automatic=false,timer,version=0,previous,command,proposal;
  function editFocus(saved,state){
    const independent=state.mode==='independent'&&!state.stale;
    const status=!saved.history?'выключено':!saved.endpoint?'только локально':
      !independent?'поиск на паузе':saved.analysis?'поиск и облако':'поиск без облака';
    focusTitle.textContent='Автоматическое наблюдение · '+status;
    const history=box('history'),search=box('focus-search'),cloud=box('focus-analysis');
    const endpoint=input('focus-url',{type:'url',spellcheck:false,dir:'ltr',placeholder:'https://search.example/search'});
    const hour=select('focus-digest',hours),tz=saved.endpoint?saved.offset:offset;
    history.checked=saved.history;search.checked=!!saved.endpoint;cloud.checked=!!saved.analysis;
    endpoint.value=saved.endpoint;hour.value=saved.digest;
    const consent=box('focus-consent'),grant=box('focus-analysis-consent'),target=el('bdi',{dir:'ltr'});
    const model=independent&&['openai','anthropic'].includes(state.current?.kind)?cloudGrant(state):null;
    const allowCloud=check(grant,el('span',{},'Разрешаю передавать в облако только тему и новые заголовки, без ссылок и истории чатов.',
      model?el('bdi',{dir:'ltr'},recipient(model)):null,cloudCost),'watch-grant');
    const issue=el('div',{role:'status',className:'warn'});
    const allowSearch=check(consent,el('span',{},'Разрешаю отправлять в SearXNG только короткие названия автоматически выбранных тем, без сообщений и ссылок.',target,
      hourlyPrefs?'До 3 тем, каждый час даже после выхода. Один вызов инструмента на тему.':
      'До 3 тем, раз в 6–24 часа по каждой, даже после выхода. Одна проверка — один вызов инструмента.'),'watch-grant');
    const network=div('stack watch-options',
      div('watch-destination',field('Публичный HTTPS-адрес SearXNG с путём /search',endpoint),field('Сводка · '+zone(tz),hour)),issue,
      model?check(cloud,'Оценивать важность новостей в облаке · платно'):null,
      allowSearch,allowCloud);
    const searchOption=check(search,'Самостоятельно искать новости по важным темам','watch-mode');
    const warning=div('muted');
    const save=button('Сохранить',()=>interestsRequest('focus.save',proposal),'primary');
    const note=el('span',{role:'status',className:'muted'});
    focusForm.replaceChildren(
      check(history,'Учитывать все сохранённые чаты, включая старые','watch-mode'),
      div('muted','JARVIS сопоставит цели и предпочтения из разных чатов на сервере. В самостоятельном режиме он может напомнить о следующем шаге. Для поиска и облачной оценки нужны отдельные разрешения.'),
      searchOption,network,warning,div('row spread watch-actions',note,save));
    let proposal;
    function updateFocus({target:control}={}){
      if(control!==consent&&control!==grant&&control!==hour)consent.checked=grant.checked=false;
      if(!history.checked)search.checked=false;
      if(!search.checked)cloud.checked=false;
      searchOption.hidden=!history.checked||!independent&&!saved.endpoint;
      network.hidden=!search.checked||!independent;
      const address=search.checked?endpoint.value:'';
      const analysis=cloud.checked?model:null;
      const digest=Number(hour.value);
      issue.textContent=invalidAddress(endpoint)?errors.invalid_source:address&&!address.endsWith('/search')?searchPathError:'';
      target.textContent=issue.textContent?'':address;
      const sameGrant=address===saved.endpoint&&analysis?.revision===saved.analysis?.revision&&
        analysis?.tier===saved.analysis?.tier;
      const changed=history.checked!==saved.history||search.checked!==!!saved.endpoint||!sameGrant||
        !!address&&digest!==saved.digest;
      allowSearch.hidden=sameGrant&&!!saved.endpoint;
      allowCloud.hidden=allowSearch.hidden||!analysis;
      note.textContent=changed?'Изменения не сохранены':saved.analysis?recipient(saved.analysis):'';
      consent.disabled=grant.disabled=!address||!!issue.textContent||!independent;
      const approved=sameGrant||consent.checked&&(!analysis||grant.checked);
      save.disabled=!changed||search.checked&&(consent.disabled||!approved);
      proposal={revision:saved.revision,history:history.checked,endpoint:address,digest,offset:tz,
        analysis:sameGrant?saved.analysis:analysis,public:!!address&&approved,policy:state.revision};
      warning.textContent=!history.checked&&saved.history?'Изучение новых сообщений останется включено в «Интересах из чатов». Автоматические наблюдения будут удалены.':
        saved.endpoint&&!search.checked?'Автоматические наблюдения будут удалены. Ручные останутся.':
        !independent&&history.checked?'Для поиска выберите «Самостоятельный» в разделе «Автономность» и сохраните настройки.':'';
      warning.hidden=!warning.textContent;
    }
    focusForm.oninput=updateFocus;
    updateFocus();
  }
  async function interestsRequest(op='interests',data={},previousPrefs){
    const state=policy;
    focusForm.disabled=profile.disabled=true;profileStatus.replaceChildren();
    try{
      const result=await api('watch.'+op,data);
      const saved=op==='focus.save';
      const prefs=saved?result:await api('watch.focus');
      const {enabled,items,revision,hourly}=saved?await api('watch.interests'):result;
      if(state!==policy)return;
      hourlyPrefs=hourly?prefs:null;
      if(hourly)update();
      if(previousPrefs?.revision!==prefs.revision)editFocus(prefs,state);
      automatic=!!prefs.endpoint;
      interests.ontoggle=()=>{
        if(interests.open&&prefs.history&&!profile.disabled)interestsRequest('interests',{},prefs);
      };
      profile.hidden=focusForm.hidden=false;learn.checked=enabled;
      learn.onchange=()=>{
        if(!learn.checked&&!confirm('Удалить профиль интересов и автоматические наблюдения? Ручные наблюдения останутся.')){
          learn.checked=true;return;
        }
        interestsRequest('learn',{enabled:learn.checked,revision});
      };
      profileTitle.textContent='Интересы из чатов · '+(enabled?`тем: ${items.length}`:'выключено');
      topics.hidden=!enabled;
      topics.replaceChildren(...items.map(item=>interest(item,revision)));
      if(enabled&&!items.length)topics.append(div('accent','Здесь появятся темы из ваших сообщений.'));
      focusForm.disabled=profile.disabled=false;
      if(op!=='interests'&&!busy)load();
    }catch(e){
      if(state!==policy)return;
      profile.hidden=focusForm.hidden=true;profileTitle.textContent='Интересы из чатов';
      focusTitle.textContent='Автоматическое наблюдение';
      const message=e.message==='stale_review'?'Настройки или интересы изменились. Обновите данные.':error(e.message);
      profileStatus.replaceChildren(message,' ',button('Обновить',()=>load(true)));
    }
  }
  focus.ontoggle=()=>{if(focus.open&&!hasDraft())editor.open=false};
  function hasDraft(){
    return topic.value||url.value||goal.value||query.value||terms.value||verify.value;
  }
  function interest(item,revision){
    const {id,reason,updated}=item;
    const name=input('interest-'+id,{value:item.topic}),rank=select('priority-'+id,priorities);
    rank.value=item.priority;
    const rename=button('Сохранить',()=>interestsRequest('rename',{id,revision,topic:name.value.trim(),priority:rank.value}));
    const forget=button('Забыть',()=>{
      if(confirm(`Удалить «${item.topic}» из интересов?`))interestsRequest('forget',{id,revision});
    },'danger');
    const draft=button('В черновик цели',()=>{
      if(busy)return;
      if(hasDraft()&&!confirm('Заменить текущий черновик наблюдения?'))return;
      reset('');initiative.checked=true;topic.value=goal.value=name.value.trim();priority.value=rank.value;
      update();editor.open=true;interests.open=false;goal.focus();
    });
    const row=div('stack rule watch-interest',div('row',field('Тема',name),field('Приоритет',rank)),
      div('muted',reason+' · '+jobTime(updated)),div('row watch-actions',rename,draft,forget));
    row.oninput=()=>{
      const value=name.value.trim();
      draft.disabled=!value||policy?.mode!=='independent'||policy.stale;
      rename.disabled=!value||(item.topic===value&&item.priority===rank.value);
    };
    row.oninput();
    return row;
  }
  function values(){
    const data={topic:topic.value.trim(),url:url.value.trim(),query:source.value==='search'?query.value.trim():'',
      terms:terms.value.split('\n').map(s=>s.trim()).filter(Boolean),minutes:Number(minutes.value),
      background:true,class:'public'};
    if(initiative.checked){
      data.initiative={goal:goal.value.trim(),verify:verify.value.trim(),days:days.valueAsNumber,
        priority:priority.value,digest:Number(digest.value),offset,analysis:null};
      if(analysis.checked&&!analysis.disabled)data.initiative.analysis=cloudGrant(policy);
    }
    return data;
  }
  function update(){
    const independent=policy?.mode==='independent'&&!policy.stale;
    modeHint.hidden=independent||!policy;
    initiative.disabled=!independent&&!initiative.checked;
    options.hidden=!initiative.checked;
    analysisOption.hidden=analysis.disabled=!independent||!['openai','anthropic'].includes(policy.current?.kind);
    if((policy&&analysis.disabled)||!initiative.checked)analysis.checked=false;
    const data=values(),search=source.value==='search',plan=data.initiative;
    const hourly=!!plan&&hourlyPrefs?.offset===plan.offset&&hourlyPrefs.digest===plan.digest;
    minutes.disabled=hourly;
    if(hourly){minutes.value='60';data.minutes=60;}
    address.textContent=search?'HTTPS-адрес SearXNG с путём /search':'Публичная HTTPS-страница без параметров и #';
    url.placeholder=search?'https://search.example/search':'https://example.org/releases';
    searchField.hidden=!search;
    const problem=[...data.topic].length>96?'Сократите тему до 96 символов.':
      invalidAddress(url)||plan&&invalidAddress(verify)?errors.invalid_source:
      search&&data.url&&!data.url.endsWith('/search')?searchPathError:
      [...data.query].length>256?'Сократите запрос до 256 символов.':
      data.terms.length>8||data.terms.some(s=>[...s].length>64)?'Укажите до 8 фраз по 64 символа или меньше.':
      plan&&[...plan.goal].length>160?'Сократите цель до 160 символов.':
      plan&&!days.validity.valid?'Срок — от 1 до 365 полных дней.':
      plan?.verify&&plan.verify===data.url?'Для сверки укажите другую страницу.':
      /\p{C}/u.test(data.topic+data.query+data.terms.join('')+(plan?.goal||''))?'Используйте только печатные символы.':'';
    issue.textContent=problem;
    const incomplete=review||!!problem||!data.topic||!data.url||(search&&!data.query)||!!(plan&&(!plan.goal||!independent));
    for(const box of [consent,verifyConsent,cloudConsent]){
      box.disabled=incomplete;box.checked=false;
    }
    save.disabled=true;
    proposal=data;
    const action=search?'отправлять публичный запрос':'проверять публичную страницу';
    const frequency=hourly?'каждый час':plan?'не чаще чем '+cadence[data.minutes]:intervals[data.minutes].toLowerCase();
    preview.replaceChildren(`Разрешаю ${action} ${frequency} даже после выхода.`,
      el('bdi',{dir:'ltr'},data.url));
    if(search)preview.append(el('bdi',{},'Запрос: '+data.query));
    preview.append('Одна проверка — один вызов инструмента.');
    if(plan&&!hourly&&data.minutes<1440)preview.append(' Без изменений интервал вырастет до суток.');
    if(!plan?.analysis)preview.append(' Облачная модель не вызывается и не получает данные.');
    second.hidden=!plan?.verify;
    if(plan?.verify)verifyPreview.replaceChildren('Разрешаю при изменениях читать вторую страницу. Ещё один вызов инструмента.',
      el('bdi',{dir:'ltr'},plan.verify));
    cloud.hidden=!plan?.analysis;
    if(plan?.analysis)cloudPreview.replaceChildren('Разрешаю отправлять в облако публичную цель и свежие фрагменты',
      plan.verify?', включая фрагмент сверки. ':'. ','Без ссылок на источники, профиля и истории чатов.',
      el('bdi',{},plan.goal),el('bdi',{dir:'ltr'},recipient(plan.analysis)),cloudCost);
  }
  form.oninput=({target})=>{
    if(target===consent||target===verifyConsent||target===cloudConsent){
      save.disabled=!consent.checked||(!second.hidden&&!verifyConsent.checked)||(!cloud.hidden&&!cloudConsent.checked);
    }else update();
  };
  function reset(text){
    const link=text.match(/https?:\/\/\S+/i)?.[0]||'';
    topic.value=text.replace(link,'').replace(/\s+/g,' ').trim();url.value=link;
    source.value='page';minutes.value='360';query.value=terms.value='';
    initiative.checked=analysis.checked=false;goal.value=verify.value='';
    days.value='30';priority.value='normal';digest.value='9';command=text;
  }
  function item(row){
    const {enabled,running,checked,next,initiative:plan,until}=row;
    const expired=plan&&until<=Date.now()/1000;
    const changed=plan?.analysis&&(plan.analysis.revision!==policy.revision||policy.stale||row.error==='provider_changed');
    const blocked=plan&&(policy.mode!=='independent'||policy.stale||changed);
    const action=(title,op,style)=>button(title,()=>change(op,row),style);
    const toggle=enabled?action('Приостановить','pause'):action('Возобновить','resume');
    toggle.disabled=!enabled&&(review||blocked);
    const checkNow=action('Проверить сейчас','check');
    checkNow.disabled=running||blocked||!!(row.price&&row.pending);
    const feedback=(label,value)=>{
      const b=button(label,()=>change('feedback',row,value));
      b.setAttribute('aria-pressed',String(row.feedback===value));
      b.disabled=running||row.feedback===value;
      return b;
    };
    const frequency=plan?'Не чаще чем '+cadence[row.minutes]:intervals[row.minutes];
    return div('watch-item stack rule',
      div('row spread',el('strong',{dir:'auto'},row.topic),
        div(enabled&&!expired?'pill':'pill off',expired?'Завершено':!enabled?'На паузе':running?'Проверяю…':frequency)),
      row.automatic?div('accent','Тема выбрана автоматически'):div('muted','Добавлено вручную'),
      row.price?div('watch-plan',plan.goal,div('muted',`До ${jobTime(until)} · Одно уведомление · Без модели`)):
      plan?div('watch-plan',row.automatic?null:el('bdi',{},plan.goal),
        div('muted',`До ${jobTime(until)} · ${priorities[plan.priority]} приоритет · Сводка в ${hours[plan.digest]} (${zone(plan.offset)})`),
        plan.analysis?el('bdi',{dir:'ltr'},recipient(plan.analysis)):div('muted','Без облачной оценки')):null,
      div('watch-target',el('bdi',{dir:'ltr'},row.url),row.query?el('bdi',{},'Запрос: '+row.query):null,
        row.price?.cards.length>1?div('muted',row.price.cards.slice(1).map(([url])=>url).join(' · ')):null,
        row.sources?.length?div('muted','Сайты в последней подборке: ',el('bdi',{dir:'ltr'},row.sources.join(' · '))):null,
        plan?.verify?el('bdi',{},'Сверка: '+plan.verify):null,
        row.terms.length?div('muted','Любая из фраз: '+row.terms.join(' · ')):null),
      div('muted',checked?'Последняя проверка: '+jobTime(checked):'Проверок пока не было',
        enabled&&!expired&&next?' · Следующая: '+jobTime(next):''),
      row.feedback?div('muted',row.feedback==='less'?'Изменения попадут только в заметки.':'Изменения отмечаются как важные.'):null,
      row.pending?div('accent',`Отложено: ${row.pending}. При паузе эти сообщения удалятся.`):null,
      row.notes?.length?el('details',{},el('summary',{},`Заметки · ${row.notes.length}`),
        el('ul',{},...row.notes.map(text=>el('li',{dir:'auto'},text)))):null,
      row.error?div('failure',error(row.error)):null,
      blocked&&!expired&&row.error!=='provider_changed'?div('warn',changed?errors.provider_changed:goalMode):null,
      plan&&!row.price&&enabled&&!expired?div('row watch-feedback',feedback('Больше такого','more'),feedback('Меньше такого','less'),
        button('Завершить цель',()=>change('feedback',row,'done'))):null,
      div('row watch-actions',expired?null:toggle,enabled&&!expired?checkNow:null,action('Удалить','delete','danger')));
  }
  async function load(refresh=false){
    clearTimeout(timer);
    const n=++version;
    try{
      if(refresh){
        const state=await api('autonomy.get');
        if(n!==version)return;
        policy=state;review=state.mode==='review';
        previous=undefined;
        notice.hidden=!review;
        update();
        await interestsRequest();
        if(n!==version)return;
      }
      const rows=await api('watch.list');
      const check=await api('watch.health');
      if(n!==version)return;
      health.className=check.healthy?'muted':'warn';
      health.textContent=(check.healthy?'Планировщик работает.':check.retrying?
        'Сбой планировщика. Повторяю проверку.':'Планировщик не отвечает. Сводка может задержаться.')+
        (check.last_pass?' Последняя проверка очереди: '+new Date(check.last_pass*1000).toLocaleString('ru-RU'):'');
      const state=JSON.stringify([rows,rows.map(row=>row.until<=Date.now()/1000)]);
      if(previous!==state){
        previous=state;list.replaceChildren(...rows.map(item));list.hidden=!rows.length;
        if(!rows.length&&!automatic&&!focus.open)editor.open=true;
      }
      if(!check.healthy||automatic||rows.some(row=>row.enabled||row.until>Date.now()/1000))timer=setTimeout(()=>{
        if(view.closest('dialog[open]'))load();
      },4000);
    }catch(e){
      if(n===version)status.replaceChildren(error(e.message),' ',button('Повторить',()=>{status.replaceChildren();load(true)}));
    }
  }
  async function change(op,row,value){
    if(busy)return;
    const stop=row.automatic?' При этих настройках JARVIS не добавит тему заново.':'';
    if(op==='delete'&&!confirm(`Удалить наблюдение «${row.topic}»?${stop}`))return;
    if(value==='done'&&!confirm(`Завершить цель «${row.initiative.goal}»? Отложенные сообщения удалятся. Возобновить цель будет нельзя.${stop}`))return;
    if(value==='less'&&row.pending&&!confirm('Оставлять изменения только в заметках и удалить отложенные сообщения?'))return;
    if(op==='pause'&&row.pending&&!confirm(`Приостановить проверки и удалить отложенные сообщения (${row.pending})?`))return;
    if(op==='resume'){
      const plan=row.initiative;
      if(plan&&row.until<=Date.now()/1000)return load();
      const source=row.url+(row.query?'\nПубличный запрос: '+row.query:'');
      const limit=plan?`До ${jobTime(row.until)} · не чаще чем ${cadence[row.minutes]}`:intervals[row.minutes];
      const local=plan?.analysis?'':' Модель не участвует и не получает данные.';
      if(!confirm(`Возобновить проверки, в том числе после выхода?\n${limit} · 1 вызов инструмента за проверку.${local}\n${source}`))return;
      if(plan?.verify&&!confirm(`При изменениях читать вторую страницу? Ещё один вызов инструмента.\n${plan.verify}`))return;
      const content=row.automatic?'тему и новые заголовки':'публичную цель и новые фрагменты'+(plan?.verify?' со сверкой':'');
      if(plan?.analysis&&!confirm(`Отправлять ${content} в облако?\n${plan.goal}\n${recipient(plan.analysis)}\n${cloudCost}`))return;
    }
    version++;clearTimeout(timer);
    form.disabled=list.disabled=busy=true;status.replaceChildren();
    try{
      await api('watch.'+op,op==='add'?row:{id:row.id,revision:row.revision,value});
      if(op==='add'){
        reset('');editor.open=false;update();
      }
    }catch(e){status.textContent=error(e.message)}
    finally{
      await load(!!status.textContent);
      form.disabled=list.disabled=busy=false;
    }
  }
  return text=>{
    if(command===undefined||text!==undefined&&text!==command)reset(text||'');
    if(text!==undefined||topic.value||url.value)editor.open=true;
    status.replaceChildren();
    if(!busy){policy=null;review=true;list.hidden=true;notice.hidden=true;focusForm.disabled=profile.disabled=true}
    update();
    if(!busy)load(true);
  };
}
