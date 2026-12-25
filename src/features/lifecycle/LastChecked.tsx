import { useEffect, useState } from "react";

export function LastChecked({ at }: { at?: number }) {
  const [, tick] = useState(0);
  useEffect(() => {
    if (!at) return;
    const timer = window.setInterval(() => tick(value => value + 1), 60_000);
    return () => window.clearInterval(timer);
  }, [at]);
  if (!at) return null;
  const minutes = Math.max(0, Math.floor((Date.now() - at) / 60_000));
  const age = minutes < 1 ? "刚刚" : minutes < 60 ? minutes + " 分钟前" :
    minutes < 1440 ? Math.floor(minutes / 60) + " 小时前" : Math.floor(minutes / 1440) + " 天前";
  return <time className="catalog-last-check" dateTime={new Date(at).toISOString()}
    title={"上次成功获取版本清单 " + new Date(at).toLocaleString()}>上次检查 {age}</time>;
}
