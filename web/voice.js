// Voice controls keep no audio or transcripts. Sent drafts follow the chat storage choice.
const choices = {};
let stopPlayback;
let recording = false;

function selection(status, key) {
  if (key === "stt") return choices.stt ?? status.stt;
  return choices.style ?? (status.style || status.styles[0]);
}

function message(error) {
  return ({
    busy: "Сервер занят другим запросом. Попробуйте ещё раз после его завершения.",
    voice_busy: "Сейчас идёт другой голосовой сеанс. Повторите позже.",
    voice_no_speech: "Не удалось разобрать речь. Попробуйте ещё раз.",
    voice_timeout: "Голосовой модуль не ответил вовремя.",
    voice_engine: "Ошибка голосового модуля. Проверьте модели на сервере.",
    voice_denied: "Проверьте выбор голоса, модули и права на файлы на сервере.",
  })[error.message] || "Не удалось обработать звук. Проверьте устройство и соединение.";
}

const listenerName = id => id ? `jarvis-listen-${id}` : "jarvis-listen";

export async function renderVoice(view, {api, el, toast, confirmAction}) {
  const status = await api("voice.status");
  function selector(key, title, values, label) {
    const select = el("select", {disabled: !values.length},
      ...values.map(value => el("option", {value}, label(value))));
    const current = selection(status, key);
    if (!values.includes(current)) {
      select.prepend(el("option", {value: "?", disabled: true},
        values.length ? "Выберите из установленных" : "Не установлено"));
      select.value = "?";
    } else {
      select.value = current;
    }
    select.onchange = () => { choices[key] = select.value; };
    return el("label", {className: "stack"}, title, select);
  }
  const preview = speakButton("Это синтезированная речь. Так звучит мой голос.",
    {api, el, toast, confirmAction});
  preview.disabled = !status.styles.length;
  preview.textContent = "Послушать пример";
  view.replaceChildren(el("div", {className: "stack"},
    el("section", {className: "panel stack"},
      selector("stt", "Распознавание речи", status.listeners, listenerName),
      el("p", {className: "muted"}, status.listeners.length
        ? "В чате нажмите «Диктовать», затем «Завершить». Запись до 30 секунд уйдёт на сервер для распознавания. Проверьте черновик перед отправкой."
        : "Установите jarvis-listen или совместимый модуль в core/bin, а его модели — в core/models на сервере.")),
    el("section", {className: "panel stack"},
      selector("style", "Голос для ответов", status.styles, id => `Supertonic · ${id}`),
      el("div", {className: "row"}, preview),
      el("p", {className: "muted"}, status.styles.length
        ? "Чтобы услышать ответ в чате, нажмите «Озвучить» под сообщением."
        : status.speaker ? "Добавьте модели в core/models/onnx, а стили — в core/models/voice_styles."
          : "Установите jarvis-speak, модели Supertonic и стили на сервере.")),
    el("p", {className: "muted"}, "Выбор действует до перезагрузки страницы. Настройки рабочего стола не изменятся.")));
}

async function encodeRecording(blob) {
  const audio = await new OfflineAudioContext(1, 1, 16000).decodeAudioData(await blob.arrayBuffer());
  const count = Math.min(audio.length, 480000);
  const bytes = new Uint8Array(count * 2);
  const view = new DataView(bytes.buffer);
  const samples = audio.getChannelData(0);
  for (let i = 0; i < count; i++) {
    const value = Math.round(samples[i] * 32768);
    view.setInt16(i * 2, Math.max(-32768, Math.min(32767, value)), true);
  }
  if (bytes.toHex) return bytes.toHex();
  const hex = Array.from({length: 256}, (_, n) => n.toString(16).padStart(2, "0"));
  let pcm = "";
  for (let i = 0; i < bytes.length; i += 8192) {
    pcm += Array.from(bytes.subarray(i, i + 8192), byte => hex[byte]).join("");
  }
  return pcm;
}

function record(button, stream) {
  return new Promise((resolve, reject) => {
    const recorder = new MediaRecorder(stream);
    const parts = [];
    let keep = false;
    const stop = accept => {
      clearTimeout(timer);
      if (accept && recorder.state === "inactive") return;
      keep = accept;
      button.disabled = true;
      if (recorder.state !== "inactive") recorder.stop();
      stream.getTracks().forEach(track => track.stop());
    };
    const cancel = () => stop(false);
    const escape = event => { if (event.key === "Escape") cancel(); };
    const observer = new MutationObserver(() => { if (!button.isConnected) cancel(); });
    recorder.ondataavailable = event => parts.push(event.data);
    recorder.onerror = () => { cancel(); reject(new Error("record")); };
    recorder.onstop = () => {
      clearTimeout(timer);
      observer.disconnect();
      document.removeEventListener("visibilitychange", cancel);
      document.removeEventListener("keydown", escape);
      window.removeEventListener("pagehide", cancel);
      resolve(keep ? new Blob(parts, {type: recorder.mimeType}) : null);
    };
    recorder.start();
    const timer = setTimeout(() => stop(true), 30000);
    document.addEventListener("visibilitychange", cancel);
    document.addEventListener("keydown", escape);
    window.addEventListener("pagehide", cancel);
    observer.observe(document.body, {subtree: true, childList: true});
    button.disabled = false;
    button.focus();
    button.classList.add("danger");
    button.removeAttribute("aria-label");
    button.removeAttribute("title");
    button.textContent = "Завершить · идёт запись";
    button.onclick = () => stop(true);
  });
}

export function micButton(textarea, {api, el, toast, confirmAction, icon}) {
  const mic = icon('M9 5a3 3 0 0 1 6 0v7a3 3 0 0 1-6 0z M5 10v2a7 7 0 0 0 14 0v-2 M12 19v3 M9 22h6');
  const button = el("button", {type: "button", title: "Диктовать", ariaLabel: "Диктовать"}, mic);
  button.onclick = start;
  async function start() {
    if (recording) return toast("Микрофон уже используется.");
    if (!navigator.mediaDevices?.getUserMedia || !window.MediaRecorder || !window.OfflineAudioContext) {
      toast("Для диктовки нужен браузер с доступом к микрофону через HTTPS или localhost.");
      return;
    }
    button.disabled = true;
    let stream;
    try {
      const status = await api("voice.status");
      const stt = selection(status, "stt");
      if (!status.listeners.includes(stt)) return toast("Выберите установленный распознаватель в разделе «Голос».");
      if (!button.isConnected || !await confirmAction(
        `Передать запись на сервер для распознавания (${listenerName(stt)})? Нажмите «Завершить» или подождите 30 секунд. Esc отменяет запись. Текст останется в черновике.`)) return;
      if (!button.isConnected || document.hidden) return;
      stopPlayback?.();
      recording = true;
      stream = await navigator.mediaDevices.getUserMedia({audio: {channelCount: 1}});
      if (!button.isConnected || document.hidden) return;
      const blob = await record(button, stream);
      recording = false;
      if (!blob) return;
      button.textContent = "Распознаю…";
      button.classList.remove("danger");
      const pcm = await encodeRecording(blob);
      if (!button.isConnected || document.hidden) return;
      const {text} = await api("voice.transcribe", {stt, pcm});
      if (!textarea.isConnected) return;
      textarea.value += (textarea.value && !/\s$/.test(textarea.value) ? " " : "") + text;
      textarea.dispatchEvent(new Event("input", {bubbles: true}));
      textarea.focus();
      toast("Речь добавлена в черновик. Проверьте текст перед отправкой.");
    } catch (error) {
      toast(error.name === "NotAllowedError" ? "Браузер не разрешил доступ к микрофону." : message(error));
    } finally {
      recording = false;
      stream?.getTracks().forEach(track => track.stop());
      button.disabled = false;
      button.onclick = start;
      button.classList.remove("danger");
      button.ariaLabel = button.title = "Диктовать";
      button.replaceChildren(mic);
    }
  }
  return button;
}

function phrases(text) {
  const chars = Array.from(text.replace(/[\x00-\x1f\x7f-\x9f\s]+/gu, " ").trim());
  const result = [];
  for (let i = 0; i < chars.length; ) {
    let end = Math.min(i + 240, chars.length);
    if (end < chars.length) {
      const space = chars.lastIndexOf(" ", end);
      if (space > i) end = space;
    }
    const phrase = chars.slice(i, end).join("").trim();
    if (phrase) result.push(phrase);
    if (result.length > 64) break;
    i = chars[end] === " " ? end + 1 : end;
  }
  return result;
}

function playFrame(context, pcm) {
  if (!pcm.length || pcm.length > 5292000 || pcm.length % 4) throw new Error("voice_engine");
  let bytes;
  if (Uint8Array.fromHex) bytes = Uint8Array.fromHex(pcm);
  else {
    bytes = new Uint8Array(pcm.length / 2);
    for (let i = 0; i < pcm.length; i += 2) bytes[i / 2] = parseInt(pcm.slice(i, i + 2), 16);
  }
  const view = new DataView(bytes.buffer);
  const audio = context.createBuffer(1, pcm.length / 4, 44100);
  const samples = audio.getChannelData(0);
  for (let i = 0; i < samples.length; i++) samples[i] = view.getInt16(i * 2, true) / 32768;
  const source = context.createBufferSource();
  source.buffer = audio;
  source.connect(context.destination);
  return new Promise(resolve => {
    source.onended = resolve;
    source.start();
  });
}

export function speakButton(text, {api, el, toast}) {
  const button = el("button", {type: "button"}, "Озвучить");
  button.onclick = start;
  async function start() {
    if (recording) return toast("Сначала завершите запись.");
    const chunks = phrases(text);
    if (!chunks.length || chunks.length > 64) return toast("Для озвучивания нужен ответ до 64 фрагментов по 240 знаков.");
    stopPlayback?.();
    const idle = button.textContent;
    let context;
    const observer = new MutationObserver(() => { if (!button.isConnected) stop(); });
    function stop() {
      if (stopPlayback !== stop) return;
      stopPlayback = null;
      observer.disconnect();
      window.removeEventListener("pagehide", stop);
      context?.close();
      button.textContent = idle;
      button.onclick = start;
    }
    stopPlayback = stop;
    button.onclick = stop;
    observer.observe(document.body, {subtree: true, childList: true});
    window.addEventListener("pagehide", stop);
    try {
      context = new AudioContext();
      button.textContent = "Остановить · подготовка";
      await context.resume();
      if (stopPlayback !== stop) return;
      const status = await api("voice.status");
      if (stopPlayback !== stop) return;
      const style = selection(status, "style");
      if (!status.styles.includes(style)) return toast("Выберите установленный голос в разделе «Голос».");
      for (const phrase of chunks) {
        if (stopPlayback !== stop) return;
        button.textContent = "Остановить · подготовка";
        const {pcm} = await api("voice.speak", {style, text: phrase});
        if (stopPlayback !== stop) return;
        button.textContent = "Остановить";
        await playFrame(context, pcm);
      }
    } catch (error) {
      if (stopPlayback === stop) toast(message(error));
    } finally {
      stop();
    }
  }
  return button;
}
