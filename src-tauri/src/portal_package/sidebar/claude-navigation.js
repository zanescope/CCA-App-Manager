(() => {
  // The connector receives only a host receipt, never approval for a switch.
  const timeout = 15000;
  let request;
  function expire(id) {
    if (request?.id !== id) return;
    window.clearTimeout(request.timer);
    request = undefined;
    status.textContent = '尚未收到打开回执，请查看是否出现本机窗口。';
  }
  return {
    initialize() {},
    bindLocal(button) {
      const url = button.dataset.url;
      if (url.startsWith('https://')) return false;
      button.addEventListener('click', event => {
        if (!event.isTrusted || event.detail > 1 || request) return;
        if (!ready) { explain(); return; }
        const id = nextId++;
        request = {
          id, deadline: performance.now() + timeout,
          timer: window.setTimeout(() => expire(id), timeout),
        };
        status.textContent = '正在请求打开本机窗口…';
        post({ id, method: 'ui/open-link', params: { url } });
      });
      return true;
    },
    receive(message) {
      if (!request || message.id !== request.id || message.method !== undefined) return false;
      if (performance.now() >= request.deadline) {
        expire(message.id);
        return true;
      }
      window.clearTimeout(request.timer);
      request = undefined;
      if (message.error || !message.result || message.result.isError) explain();
      else status.textContent = '已请求打开本机窗口，请在管理器中查看。';
      return true;
    },
  };
})()
