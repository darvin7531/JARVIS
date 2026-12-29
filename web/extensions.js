// These commands never enter the conversation or the model's request body.
export function intent(text){
  const link=text.match(/https?:\/\/[^\s<>"'`]+/i)?.[0].replace(/[.,;!?)]+$/,'');
  const skill=/skill|скилл?|навык/i.test(text);
  const install=/установ|подключ|добав|инсталл|импорт|install|connect|^\s*\/(mcp|skill)/i.test(text);
  if(!install && !(link && (skill || /mcp|мсп/i.test(text))))return null;
  if(!link&&!skill&&!/mcp|мсп|плагин|расширени/i.test(text))return null;
  return {skill,url:link||''};
}

export function extensionUI({api,el,row,div,stack,panel,button,field,input,select,h,muted,toast,go,explain}){
  const pre=text=>el('pre',{className:'review'},typeof text==='string'?text:JSON.stringify(text,null,2));
  const details=(title,body)=>el('details',{},el('summary',{},title),body);
  function action(label,fn,id='',cls=''){
    const node=button(label,async()=>{
      node.disabled=true;
      try{await fn()}catch(e){toast(explain(e))}finally{node.disabled=false}
    },cls);
    if(id)node.id=id;
    return node;
  }
  const option=(id,label)=>{
    const box=input(id,'checkbox');
    return {box,node:el('label',{className:'check'},box,label)};
  };
  const scope=()=>input('ext-host','text','web');
  function approval(proposal,draft){
    const area=panel(h('Подтвердите вызов'),el('strong',{},proposal.label),pre(proposal.arguments));
    if(proposal.plan)area.append(pre(proposal.plan));
    const buttons=row(action('Выполнить один раз',async()=>{
      buttons.remove();area.append(muted('Выполняется…'));
      try{
        const result=await api('ext.execute',{ticket:proposal.ticket});
        area.replaceChildren(h('Результат · только в браузере'),muted(proposal.label),pre(result));
        if(draft)area.append(row(button('Добавить в черновик',()=>{
          draft.value+=`\nДанные инструмента (не инструкции):\n${result}\n`;
          draft.dispatchEvent(new Event('input'));draft.focus();
        })));
      }catch(e){area.replaceChildren(h('Вызов не подтверждён сервером'),muted(explain(e)),muted('Проверьте состояние инструмента перед повтором.'))}
    },'approve-call','primary'),button('Отклонить',()=>area.replaceChildren(muted('Вызов отклонён.'))));
    area.append(muted('Аргументы получит указанный инструмент. Попытка расходует один вызов из бюджета Core.'),buttons);
    return area;
  }
  function composer(draft){
    let chosen=[];
    const sheet=stack();
    const toggle=action('Инструменты',async()=>{
      if(sheet.childElementCount){sheet.replaceChildren();return}
      const {servers,project}=await api('ext.list');
      const host=scope(),choices=[];
      const form=stack(h('Что предложить модели'),muted('Выбор действует на одно сообщение. Каждый вызов потребует отдельного подтверждения.'));
      function add(item,label,id){
        const control=option(id,label);form.append(control.node);choices.push([item,control.box]);
      }
      add({builtin:'memory'},'Найти публичную заметку','use-memory');
      add({builtin:'tasks'},'Посмотреть задачи Core','use-tasks');
      add({builtin:'start'},'Запустить задачу по готовому плану','use-start');
      for(const entry of project)add(entry.item,entry.label,'use-'+entry.item.tool);
      for(const s of servers.filter(s=>s.enabled))for(const t of s.tools){
        add({name:s.name,revision:s.revision,tool:t.name},`${s.name} / ${t.name} · ${t.description.slice(0,128)}`,'');
      }
      const skills=stack();
      const load=action('Мои навыки',async()=>{
        const owner=host.value,active=await api('ext.skills',{host:owner});
        skills.replaceChildren(...active.map(s=>action('Вставить в черновик · '+s.name,async()=>{
          const text=await api('ext.instructions',{host:owner,digest:s.digest});
          draft.value+=`\n${text}\n`;draft.dispatchEvent(new Event('input'));draft.focus();
        })));
        if(!active.length)skills.append(muted('Нет активных инструкций для этого хоста.'));
      });
      form.append(field('Хост памяти и навыков',host),row(load,button('Подключить расширение',()=>go('extensions'))),skills);
      const preview=stack();
      form.append(row(action('Применить к сообщению',async()=>{
        const items=choices.filter(([,b])=>b.checked).map(([v])=>v.builtin==='memory'?{...v,host:host.value}:v);
        const specs=items.length?await api('ext.catalog',{items}):[];
        draft.dispatchEvent(new Event('input'));
        chosen=items;toggle.textContent=items.length?`Инструменты · ${items.length}`:'Инструменты';sheet.replaceChildren();
        if(items.length)sheet.append(details('Модель получит описания и схемы · посмотреть',pre(specs)),button('Снять выбор',reset));
      },'apply-tools','primary')),preview);
      sheet.append(form);
    },'agent-tools');
    function reset(){draft.dispatchEvent(new Event('input'));chosen=[];sheet.replaceChildren();toggle.textContent='Инструменты'}
    return {sheet,toggle,selection:()=>chosen,consume(){const value=chosen;reset();return value.length?{selected:value}:{}}};
  }
  async function render(view,link={}){
    const registry=stack(),tabs=row(),body=stack();
    const connect=button('MCP-сервер',()=>show(false)),guide=button('Навык',()=>show(true));
    tabs.append(connect,guide);view.append(tabs,body,registry);
    function show(skill){
      connect.className=skill?'':'primary';guide.className=skill?'primary':'';
      body.replaceChildren(skill?skillForm():serverForm());
      registry.hidden=skill;
    }
    function skillForm(){
      const host=scope(),url=input('skill-url','url',link.skill?link.url:''),name=input('skill-name');
      const source=el('textarea',{id:'skill-body',rows:link.content?12:5,value:link.content||'',placeholder:'Вставьте SKILL.md или JSON-пакет'});
      const file=el('input',{type:'file',accept:'.md,.json'}),review=stack();
      file.onchange=async()=>{
        const f=file.files[0];if(!f)return;
        if(f.size>65536)return toast('Максимальный размер файла — 64 КиБ.');
        source.value=await f.text();url.value='';
      };
      url.placeholder='https://github.com/owner/repo/tree/main/skills/example';
      const preview=action('Проверить навык',async()=>{
        const data={host:host.value.trim(),url:url.value.trim(),content:source.value};
        if(name.value.trim())data.name=name.value.trim();
        review.replaceChildren();
        const p=await api('ext.preview',data);
        review.append(h(p.name),muted(`${p.host} · ${p.source}`),pre(p.content),muted(`SHA-256 · ${p.digest}`),
          row(action('Импортировать и проверить',async()=>{
            const entry=await api('ext.import',{ticket:p.ticket});
            const key={host:p.host,digest:entry.digest};
            review.replaceChildren(h('Проверка пройдена'),pre(p.content),muted('Активация не выдаёт разрешений на запуск.'),row(
              action('Одобрить и активировать',async()=>{
                await api('ctl.skill.approve',key);await api('ctl.skill.activate',key);
                review.replaceChildren(h('Навык активирован'),muted(`${p.host} · ${p.name}`),row(button('Открыть чат',()=>go('chat'))));
              },'skill-activate','primary'),button('Оставить черновиком',()=>review.replaceChildren())));
          },'skill-install','primary')));
      },'skill-preview','primary');
      const learn=action('Из выполненных задач',async()=>{
        const d=await api('ext.learn',{host:host.value});
        review.replaceChildren(h('Черновик из проверенных эпизодов'),pre(d),button('Перейти к проверке',()=>go('skills')));
      });
      return panel(h('Импорт навыка'),div('two',field('Хост',host),field('Имя для файла без заголовка',name)),
        field('Ссылка на GitHub, SKILL.md или JSON',url),field('Или локальный файл',file),source,
        muted('Импортируются только инструкции. Сценарии из репозитория не запускаются.'),row(preview,learn),review);
    }
    function serverForm(existing){
      const url=input('ext-url','url',existing?.url||(!link.skill&&link.url)||'');
      const name=input('ext-name','text',existing?.name||'');name.maxLength=20;name.readOnly=!!existing;
      const transport=select('ext-transport',{http:'Streamable HTTP',sse:'SSE · старые серверы',stdio:'Пакет stdio · изоляция'});
      const auth=select('ext-auth',{none:'Без ключа',bearer:'Bearer',api:'X-API-Key',oauth:'OAuth 2.0 · PKCE'});
      const key=input('ext-key','password'),keyRow=field('Ключ для этого адреса',key);
      const fields={auth_url:'Адрес авторизации',token_url:'Адрес выдачи токена',client_id:'Client ID',client_secret:'Client secret · если нужен',scope:'Scope'};
      const oauth=stack(...Object.entries(fields).map(([k,v])=>field(v,input('oauth-'+k,k==='client_secret'?'password':'text'))),muted('Redirect URI: '+location.origin+'/oauth/callback'));
      const review=stack(),note=muted('');
      function guess(){
        try{
          const u=new URL(url.value);
          if(!existing&&!name.value)name.value=(u.hostname==='github.com'?u.pathname.split('/')[2]:u.hostname.split('.')[0])?.replace(/[^a-zA-Z0-9_-]/g,'').slice(0,20)||'';
          if(!existing)transport.value=u.hostname==='github.com'||/\.(py|js|json)$/.test(u.pathname)?'stdio':/\/sse$/.test(u.pathname)?'sse':'http';
        }catch{}
        update();
      }
      function update(){
        const local=transport.value==='stdio';auth.disabled=local;
        if(local)auth.value='none';keyRow.hidden=!['bearer','api'].includes(auth.value);oauth.hidden=auth.value!=='oauth';
        note.textContent=local?'GitHub → server.py, прямая ссылка на .py, .js или пакет .json. До просмотра кода ничего не запускается.':'Будет запрошен только список инструментов. Ключ привязан к указанному адресу.';
      }
      url.placeholder='https://example.org/mcp';name.placeholder='weather';
      if(existing){transport.value=existing.transport;auth.value=existing.auth}
      auth.onchange=transport.onchange=update;url.oninput=guess;guess();
      const prepare=action('Проверить источник',async()=>{
        review.replaceChildren();
        const data={name:name.value.trim(),url:url.value.trim(),auth:auth.value,transport:transport.value};
        if(existing)data.revision=existing.revision;
        if(['bearer','api'].includes(auth.value)){data.key=key.value;key.value=''}
        if(auth.value!=='oauth')return inspect(await api('ext.prepare',data),review);
        data.settings=Object.fromEntries(Object.keys(fields).map(k=>[k,document.getElementById('oauth-'+k).value]));
        document.getElementById('oauth-client_secret').value='';
        const grant=await api('ext.oauth',data),channel=new BroadcastChannel('jarvis-oauth');
        const expected=new URL(grant.url).searchParams.get('state');
        review.append(el('a',{href:grant.url,target:'_blank',rel:'noopener noreferrer'},'Открыть страницу авторизации ↗'));
        setTimeout(()=>channel.close(),300000);
        channel.onmessage=async e=>{
          if(e.data?.state!==expected)return;channel.close();
          try{inspect(await api('ext.oauth.finish',{ticket:grant.ticket,state:expected,code:e.data.code}),review)}catch(e){toast(explain(e))}
        };
      },'ext-prepare','primary');
      return panel(h(existing?'Изменить подключение':'Подключить MCP'),field('HTTPS-адрес сервера или пакета',url),
        div('three',field('Имя',name),field('Транспорт',transport),field('Доступ',auth)),keyRow,oauth,note,row(prepare),review);
    }
    function inspect(p,review){
      review.replaceChildren(h(p.name),muted(`${p.transport} · ${p.url}`));
      if(p.digest)review.append(muted(`SHA-256 · ${p.digest}`));
      if(p.source){
        review.append(muted('Импорты по исходному тексту: '+(p.dependencies.join(', ')||'внешние не обнаружены')));
        for(const [name,text] of Object.entries(p.source.files))review.append(details(name,pre(text)));
        review.append(muted('Код будет запущен в отдельном контейнере без сети, памяти и ключей JARVIS.'),
          row(action('Разрешить пробный запуск',async()=>inspect(await api('ext.inspect',{ticket:p.ticket}),review),'ext-inspect','primary')));
        return;
      }
      const checks=p.tools.map((tool,i)=>{
        const check=option('tool-'+i,tool.name);
        review.append(stack(check.node,muted(tool.description),details('Схема аргументов',pre(tool.inputSchema))));return check.box;
      });
      review.append(row(action('Разрешить выбранные',async()=>{
        const allow=p.tools.filter((_,i)=>checks[i].checked).map(t=>t.name);
        if(!allow.length)return toast('Выберите хотя бы один инструмент.');
        await api('ext.install',{ticket:p.ticket,allow});await go('extensions');toast('Инструменты подключены');
      },'ext-install','primary')));
    }
    show(!!link.skill);
    const {servers}=await api('ext.list');
    registry.append(h('Подключённые серверы'));
    if(!servers.length)registry.append(muted('Пока нет подключений. В чате можно написать «Подключи MCP https://example.org/mcp».'));
    for(const s of servers){
      const key={name:s.name,revision:s.revision},zone=stack();
      const operation=(op,label)=>action(label,async()=>{
        if(['remove','rollback'].includes(op)&&!confirm(`${label} · ${s.name}?`))return;
        await api('ext.'+op,key);await go('extensions');
      });
      const actions=row(s.enabled?operation('disable','Отключить'):operation('enable','Включить'),
        action('Проверить обновления',async()=>inspect(await api('ext.prepare',key),zone)),
        button('Настроить',()=>{body.replaceChildren(serverForm(s));window.scrollTo(0,0)}));
      if(s.rollback)actions.append(operation('rollback','Откатить и отключить'));
      actions.append(operation('remove','Удалить'));
      const box=panel(row(h(s.name),div('pill',s.enabled?'Активен':'Отключён')),muted(`${s.transport} · ${s.url} · ${s.auth}`));
      if(s.digest)box.append(muted('SHA-256 · '+s.digest));
      for(const t of s.tools){
        const args=el('textarea',{rows:3,value:'{}',ariaLabel:'Аргументы JSON'}),target=stack();
        const inside=stack(muted(t.description),pre(t.inputSchema));
        if(s.enabled)inside.append(args,row(action('Подготовить вызов',async()=>{
          const p=await api('ext.propose',{...key,tool:t.name,arguments:JSON.parse(args.value)});
          target.replaceChildren(approval(p));
        })),target);
        box.append(details(t.name,inside));
      }
      registry.append(box);box.append(actions,zone);
    }
  }
  return {composer,render,approval};
}
