const fields=new URLSearchParams(location.search);
history.replaceState(null,'','/oauth/callback');
const channel=new BroadcastChannel('jarvis-oauth');
channel.postMessage({code:fields.get('code'),state:fields.get('state')});
channel.close();window.close();
document.querySelector('p').textContent='Вернитесь в панель JARVIS.';
