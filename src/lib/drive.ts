/**
 * Checks a pasted Google OAuth client ID before it is saved, so a wrong value is caught in the
 * field rather than as a sign-in error in the browser. Empty is allowed (it clears the setting).
 */
export function checkClientId(value: string): string | null {
  const v = value.trim()
  if (v === '') return null
  if (/^GOCSPX-/i.test(v)) return 'That is the client secret. The client ID is the other value: it ends in .apps.googleusercontent.com.'
  if (/\s/.test(v)) return 'A client ID has no spaces. Copy it again from Google Cloud.'
  if (!/^\d+-[a-z0-9]+\.apps\.googleusercontent\.com$/i.test(v)) return 'That does not look like a client ID. It looks like 1234567890-abc123.apps.googleusercontent.com.'
  return null
}

/** The Google Cloud pages the Drive setup links to. The backend opens only these. */
export const CLOUD_LINKS = {
  project: 'https://console.cloud.google.com/projectcreate',
  driveApi: 'https://console.cloud.google.com/apis/library/drive.googleapis.com',
  consent: 'https://console.cloud.google.com/auth/overview',
  audience: 'https://console.cloud.google.com/auth/audience',
  client: 'https://console.cloud.google.com/auth/clients/create'
} as const
