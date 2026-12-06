(() => {
  const statusPage = { name: 'open_codex_status_page', receipt: 'cca/statusPage', title: ' Codex Desktop 状态页' };
  const officialPreview = { name: 'open_codex_official_preview', receipt: 'cca/officialPreview', title: '切回官方订阅的预览' };
  const savedPreview = { name: 'open_codex_saved_provider_preview', receipt: 'cca/savedProviderPreview', title: '切至已保存 API 线路的预览' };
  let serverTools = false;
  let request;
  const timeout = 15000;
  const timeoutMessage = '尚未收到打开回执，请查看是否出现本机窗口。';

  function open(action, link) {
    if (!ready) { explain(); return; }
    if (request) return;
    if (!link && !serverTools) { explain(); return; }
    const id = nextId++;
    status.textContent = '正在请求打开' + action.title + '…';
    const timer = window.setTimeout(() => {
      if (request?.id !== id) return;
      request = undefined;
      status.textContent = timeoutMessage;
    }, timeout);
    request = { id, action, timer, deadline: performance.now() + timeout, viaLink: !!link };
    if (link) post({ id, method: 'ui/open-link', params: { url: link } });
    else post({ id, method: 'tools/call', params: { name: action.name, arguments: {} } });
  }

  function bindPreview(id, action) {
    document.getElementById(id)?.addEventListener('click', event => {
      if (event.isTrusted && event.detail <= 1) open(action);
    });
  }
  bindPreview('official-preview', officialPreview);
  bindPreview('saved-provider-preview', savedPreview);
  return {
    initialize(capabilities) { serverTools = !!capabilities?.serverTools; },
    openStatusPage(link) { open(statusPage, link); },
    receive(message) {
      if (!request || request.id !== message.id) return false;
      const { action, timer, deadline, viaLink } = request;
      window.clearTimeout(timer);
      request = undefined;
      if (performance.now() >= deadline) {
        status.textContent = timeoutMessage;
        return true;
      }
      const dispatched = !message.error && message.result && !message.result.isError &&
        (viaLink || message.result._meta?.[action.receipt] === 'dispatched');
      if (dispatched && action !== statusPage) {
        status.textContent = '已请求打开' + action.title + '。请在本机窗口查看变更并确认。';
      } else {
        status.textContent = dispatched ? '已请求打开' + action.title + '。' :
          '未能打开' + action.title + '，请检查是否已安装支持本机入口的发行版。';
      }
      return true;
    },
  };
})()
