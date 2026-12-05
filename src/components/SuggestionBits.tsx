import { Fragment } from 'react'
import { confidenceLabel, pathPieces, sourceLabel } from '../lib/suggestions'
import type { DetectedApp, SaveSuggestion } from '../types'

/** A path that wraps only between folders (never inside a folder's name), with the full path on hover. */
export function PathText({ path, full, className }: { path: string; full?: string; className?: string }) {
  return (
    <span className={`path-text mono${className ? ` ${className}` : ''}`} title={full ?? path}>
      {pathPieces(path).map((piece, i) => (
        <Fragment key={i}>
          <span className="path-piece">{piece}</span>
          <wbr />
        </Fragment>
      ))}
    </span>
  )
}

/** Where a suggested save folder came from, and how sure Fireplace is about it. */
export function SuggestionSource({ suggestion }: { suggestion: SaveSuggestion }) {
  return (
    <span className="sugg-source">
      <span className={`sugg-confidence is-${suggestion.confidence}`}>{confidenceLabel(suggestion.confidence)}</span>
      <span className="sugg-origin">{sourceLabel(suggestion)}</span>
    </span>
  )
}

/** "Steam app 367520 · from steam_appid.txt" */
export function DetectedAppNote({ app }: { app: DetectedApp }) {
  const file = app.source.split('\\').pop() ?? app.source
  return (
    <span className="detected-app" title={`Found in ${app.source}`}>
      Steam app {app.appId} · from <span className="mono">{file}</span>
    </span>
  )
}
