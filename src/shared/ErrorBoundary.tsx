import { Component, type ErrorInfo, type ReactNode } from "react";

interface Props {
  children: ReactNode;
}

interface State {
  hasError: boolean;
  message: string;
}

export class ErrorBoundary extends Component<Props, State> {
  state: State = { hasError: false, message: "" };

  static getDerivedStateFromError(error: unknown): State {
    const message = error instanceof Error ? error.message : String(error ?? "未知渲染异常");
    return { hasError: true, message };
  }

  componentDidCatch(_error: unknown, _info: ErrorInfo) {
    // Keep rendering resilient without emitting telemetry.
  }

  render() {
    if (!this.state.hasError) {
      return this.props.children;
    }
    return (
      <main className="workspace-scroll" style={{ height: "100vh" }}>
        <div className="workspace-inner">
          <section className="card" role="alert">
            <h2 className="card-title">界面遇到意外异常</h2>
            <p className="brand-sub" style={{ marginTop: 6 }}>
              本地文件与配置未受影响，你可以尝试重新渲染当前视图。
            </p>
            {this.state.message && (
              <details className="details-box" style={{ marginTop: 10 }}>
                <summary>查看技术详情</summary>
                <div className="mono">{this.state.message}</div>
              </details>
            )}
            <div className="card-actions">
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => this.setState({ hasError: false, message: "" })}
              >
                重新加载界面
              </button>
            </div>
          </section>
        </div>
      </main>
    );
  }
}
