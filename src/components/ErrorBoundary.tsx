import { Component, useState, type ErrorInfo, type ReactNode } from 'react'
import { api, errorText } from '../api'
import { TitleBar } from './TitleBar'
import { Icon, Spinner } from './ui'

/** Sends an interface error to fireplace.log. Never throws: logging must not make things worse. */
export function reportClientError(what: string, error: unknown): void {
  const text = error instanceof Error ? `${error.name}: ${error.message}\n${error.stack ?? ''}` : errorText(error)
  try {
    void api.logClientError(`${what}: ${text}`).catch(() => undefined)
  } catch {
    // No backend (the plain-browser preview): nothing to log to.
  }
}

interface State {
  error: Error | null
}

/**
 * The last line of defence for the interface. If a view throws while rendering, the window shows
 * a calm page with the two things that help, instead of going blank: reload, and copy the details
 * for a bug report. Games, saves and backups are not affected: they live in the backend.
 */
export class ErrorBoundary extends Component<{ children: ReactNode }, State> {
  state: State = { error: null }

  static getDerivedStateFromError(error: Error): State {
    return { error }
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    reportClientError(`view crashed${info.componentStack ? ` (in ${info.componentStack.trim().split('\n')[0]?.trim()})` : ''}`, error)
  }

  render() {
    if (this.state.error) return <Crashed error={this.state.error} />
    return this.props.children
  }
}

function Crashed({ error }: { error: Error }) {
  const [copy, setCopy] = useState<'idle' | 'working' | 'done' | 'failed'>('idle')
  const copyDiagnostics = async () => {
    setCopy('working')
    const crash = `--- interface error ---\n${error.name}: ${error.message}\n${error.stack ?? ''}\n`
    let report = ''
    try {
      report = (await api.getDiagnostics()).report
    } catch {
      report = '(The diagnostics could not be read from the app.)\n'
    }
    try {
      await navigator.clipboard.writeText(`${report}\n${crash}`)
      setCopy('done')
    } catch {
      setCopy('failed')
    }
  }
  return (
    // The title bar comes along so a frameless window can still be moved and closed.
    <div className="app app-plain">
      <TitleBar />
      <main className="main">
        <div className="boot boot-error crashed" role="alert">
          <Icon name="alert" size={28} />
          <h1>Something in this window broke</h1>
          <p>Your games, saves and backups are fine: they are kept apart from this window. Reloading usually fixes it. If it keeps happening, copy the diagnostics into a bug report.</p>
          <p className="mono crashed-detail">{error.message}</p>
          <div className="row row-center">
            <button className="btn btn-primary" onClick={() => window.location.reload()}>
              Reload
            </button>
            <button className="btn" onClick={() => void copyDiagnostics()} disabled={copy === 'working'}>
              {copy === 'working' ? <Spinner /> : <Icon name={copy === 'done' ? 'check' : 'copy'} size={15} />}
              {copy === 'done' ? 'Copied' : copy === 'failed' ? 'Could not copy' : 'Copy diagnostics'}
            </button>
          </div>
        </div>
      </main>
    </div>
  )
}
