import { Component, type ErrorInfo, type ReactNode } from "react";

interface Props {
  children: ReactNode;
}

interface State {
  hasError: boolean;
}

export class ErrorBoundary extends Component<Props, State> {
  state: State = { hasError: false };

  static getDerivedStateFromError(): State {
    return { hasError: true };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    // Keep diagnostics in developer console only; no secrets are rendered here.
    console.error("FileBox UI error", error, info.componentStack);
  }

  render() {
    if (this.state.hasError) {
      return (
        <div className="error-boundary">
          <div className="panel">
            <h1 className="panel-title">Something went wrong</h1>
            <p className="muted mt-sm">
              The interface hit an unexpected error. Your encrypted data is safe.
            </p>
            <button
              type="button"
              className="btn btn-primary mt-md"
              onClick={() => window.location.reload()}
            >
              Reload FileBox
            </button>
          </div>
        </div>
      );
    }
    return this.props.children;
  }
}
