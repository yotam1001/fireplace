import { useEffect, useId, useMemo, useState, type CSSProperties, type FormEvent, type KeyboardEvent, type ReactNode } from 'react'
import { api } from '../api'
import { formatPlaytime, formatRelative } from '../format'
import { rarityLabel } from '../lib/achievements'
import { achievementsOn, cleanName as cleanGameName } from '../lib/library'
import {
  BADGES,
  FRAMES,
  NAME_MAX,
  THEMES,
  badgeById,
  badgesEarned,
  cleanName,
  experience,
  hasArt,
  isPlayed,
  isUnlocked,
  levelOf,
  playedGames,
  profileStats,
  recentlyPlayed,
  useProfile,
  type Avatar as AvatarChoice,
  type Badge,
  type FrameId,
  type Profile,
  type Stats,
  type ThemeId, pictureToPhoto } from '../lib/profile'
import type { Achievement, AppState, Game } from '../types'
import { AchievementIcon } from './Achievements'
import { isPerfect, PerfectMedal } from './Badge'
import { Cover, WideArt } from './Cover'
import { useGameActions } from './GameActions'
import { BadgeMedal } from './profile/BadgeMedal'
import { ProfileScene, sceneOf, tintOf, type Scene } from './profile/ProfileScene'
import { Field, Icon, Modal, Spinner } from './ui'

// The player's profile, Steam-style: a name, a level, badges, and the games actually played, with
// the header built from their art. Laid out like a magazine page rather than a dashboard: one
// header, then a main column of showcases and a quiet side column of facts and badges.

const themeOf = (id: ThemeId) => THEMES.find((t) => t.id === id) ?? (THEMES[0] as (typeof THEMES)[number])

/** The theme's colours as CSS variables, for the profile and anything showing its avatar. */
export function themeVars(id: ThemeId): CSSProperties {
  // The default profile theme follows the app's accent (and its deeper shade in the light theme),
  // so the profile never brings a fourth colour of its own.
  if (id === 'hearth') return { '--pf-accent': 'var(--ember)', '--pf-deep': 'color-mix(in oklab, var(--ember) 25%, #0e0d0d)' } as CSSProperties
  const t = themeOf(id)
  return { '--pf-accent': t.accent, '--pf-deep': t.deep } as CSSProperties
}

/** The page's colours: the theme's, and the tint of the art behind the header. */
function pageVars(theme: ThemeId, scene: Scene): CSSProperties {
  const tint = tintOf(scene.lead)
  return { ...themeVars(theme), ...(tint ? { '--pf-tint': tint } : {}) } as CSSProperties
}

/** The avatar with its frame. `size` in px. */
export function ProfileAvatar({ profile, games, size, frame }: { profile: Profile; games: readonly Game[]; size: number; frame?: FrameId }) {
  const game = profile.avatar.kind === 'game' ? games.find((g) => g.id === (profile.avatar as { gameId: string }).gameId) : undefined
  const initial = Array.from(profile.name.trim())[0]?.toUpperCase() ?? '?'
  const shownFrame = frame ?? profile.frame
  return (
    <span className={`pf-avatar pf-frame-${shownFrame}`} style={{ ...themeVars(profile.theme), '--pf-size': `${size}px` } as CSSProperties} aria-hidden="true">
      <span className="pf-avatar-art">
        {profile.avatar.kind === 'photo' && profile.photo ? <img className="pf-photo" src={profile.photo} alt="" draggable={false} /> : game ? <Cover game={game} plain /> : <span className="pf-monogram">{initial}</span>}
      </span>
    </span>
  )
}

/** The level: the number in a fine ring whose colour moves every ten levels. */
function LevelMark({ level, size = 'md' }: { level: number; size?: 'md' | 'lg' }) {
  return (
    <span className={`pf-level pf-level-${size} pf-level-${Math.min(9, Math.floor(level / 10))}`}>
      <span className="sr-only">Level </span>
      {level}
    </span>
  )
}

const hours = (seconds: number) => Math.floor(seconds / 3600)
const nf = (n: number) => n.toLocaleString()

/** Unlocked achievements across games, with their game. */
interface Earned {
  game: Game
  a: Achievement
}

/**
 * Reads the achievement lists of the games with unlocks (most recently played first, at most 40),
 * one after another so the backend is never flooded. Re-reads when a summary changes.
 */
function useEarnedAchievements(games: readonly Game[], enabled: boolean): { items: Earned[]; loading: boolean } {
  const wanted = useMemo(
    () =>
      games
        .filter((g) => (g.achievements?.unlocked ?? 0) > 0)
        .sort((a, b) => (b.lastPlayedAt ?? '').localeCompare(a.lastPlayedAt ?? ''))
        .slice(0, 40),
    [games]
  )
  const key = wanted.map((g) => `${g.id}:${g.achievements?.updatedAt}`).join('|')
  const [result, setResult] = useState<{ key: string; items: Earned[] } | null>(null)
  useEffect(() => {
    if (!enabled) return
    let cancelled = false
    void (async () => {
      const items: Earned[] = []
      for (const game of wanted) {
        if (cancelled) return
        try {
          const list = await api.getAchievements(game.id)
          for (const a of list.items) if (a.unlocked) items.push({ game, a })
        } catch {
          // A game whose list cannot be read is left out; its page says why.
        }
      }
      if (!cancelled) setResult({ key, items })
    })()
    return () => {
      cancelled = true
    }
    // `key` stands for `wanted`: it changes exactly when the games or their summaries do.
  }, [key, enabled])
  return { items: result?.items ?? [], loading: enabled && result?.key !== key }
}

const byNewest = (x: Earned, y: Earned) => (y.a.unlockedAt ?? '').localeCompare(x.a.unlockedAt ?? '')

export function ProfilePage({ games, state }: { games: Game[]; state: AppState }) {
  const [profile, setProfile] = useProfile()
  const [editing, setEditing] = useState(false)
  const actions = useGameActions()
  const stats = useMemo(() => profileStats(games), [games])
  const earned = useMemo(() => badgesEarned(stats), [stats])
  const xp = experience(stats)
  const lvl = levelOf(xp)
  const achOn = achievementsOn(state)
  const { items: unlocks, loading } = useEarnedAchievements(games, achOn)
  const scene = useMemo(() => sceneOf(profile, games), [profile, games])

  if (!profile.name) return <NamePrompt games={games} onSave={(name) => setProfile({ name })} />

  const played = playedGames(games)
  const recent = recentlyPlayed(games, 3)
  const favorite = games.find((g) => g.id === profile.favoriteGame) ?? played[0]
  const featured = badgeById(profile.featuredBadge)
  const featuredEarned = featured && earned.some((b) => b.id === featured.id) ? featured : undefined
  const nowPlaying = games.find((g) => state.running.includes(g.id))
  const unlocksByGame = new Map<string, Earned[]>()
  for (const u of [...unlocks].sort(byNewest)) unlocksByGame.set(u.game.id, [...(unlocksByGame.get(u.game.id) ?? []), u])

  return (
    <div className="page profile" style={pageVars(profile.theme, scene)}>
      <header className="pf-hero" aria-labelledby="pf-name">
        <ProfileScene scene={scene} />
        <button className="btn pf-edit" onClick={() => setEditing(true)}>
          <Icon name="pencil" size={14} /> Edit profile
        </button>
        <div className="pf-hero-body">
          <ProfileAvatar profile={profile} games={games} size={148} />
          <div className="pf-id">
            <h1 id="pf-name" className="pf-name">
              {profile.name}
            </h1>
            <p className="pf-status">
              {nowPlaying ? (
                <>
                  <span className="pf-live" aria-hidden="true" />
                  Playing <button onClick={() => actions.open(nowPlaying.id)}>{cleanGameName(nowPlaying.name)}</button>
                </>
              ) : stats.played > 0 ? (
                <>
                  {nf(hours(stats.seconds))} hours across {stats.played} {stats.played === 1 ? 'game' : 'games'}
                </>
              ) : (
                'No games played yet'
              )}
            </p>
          </div>
          <div className="pf-standing">
            <div className="pf-standing-level" title={`${nf(xp)} XP`}>
              <span className="pf-eyebrow">Level</span>
              <LevelMark level={lvl.level} size="lg" />
            </div>
            {featuredEarned && (
              <div className="pf-standing-badge" title={`${featuredEarned.name}: ${featuredEarned.how}`}>
                <BadgeMedal badge={featuredEarned} earned size={64} />
                <span className="pf-standing-badge-name">{featuredEarned.name}</span>
              </div>
            )}
          </div>
        </div>
      </header>

      <div className="pf-body">
        <div className="pf-main">
          <Section title="Recent activity" aside={played.length > 0 ? `${nf(hours(stats.seconds))} hours on record` : undefined}>
            {recent.length === 0 ? (
              <p className="pf-empty">Games you play show up here, with their time and achievements.</p>
            ) : (
              <ul className="pf-recent">
                {recent.map((g) => (
                  <RecentGame key={g.id} game={g} running={state.running.includes(g.id)} achOn={achOn} unlocks={unlocksByGame.get(g.id) ?? []} onOpen={(tab) => actions.open(g.id, false, tab)} />
                ))}
              </ul>
            )}
          </Section>

          {favorite && (
            <Section title={profile.favoriteGame ? 'Favourite game' : 'Most played'}>
              <FavoriteGame game={favorite} achOn={achOn} onOpen={() => actions.open(favorite.id)} />
            </Section>
          )}

          {achOn && stats.achievementsTotal > 0 && (
            <Section title="Achievement showcase" aside={loading ? <Spinner /> : undefined} busy={loading}>
              <AchievementShowcase games={games} stats={stats} unlocks={unlocks} loading={loading} onOpen={(id) => actions.open(id, false, 'achievements')} />
            </Section>
          )}

          {played.length > 0 && (
            <Section title="Games" aside={`${played.length} played of ${stats.games}`}>
              <ul className="pf-shelf">
                {played.map((g) => (
                  <li key={g.id}>
                    <button className="pf-shelf-game" onClick={() => actions.open(g.id)} title={g.name} aria-label={`${cleanGameName(g.name)}, ${g.playtimeSeconds >= 60 ? formatPlaytime(g.playtimeSeconds) : 'just started'}${achOn && isPerfect(g.achievements) ? ', every achievement earned' : ''}`}>
                      <Cover game={g} />
                      {achOn && isPerfect(g.achievements) && (
                        <span className="pf-shelf-medal">
                          <PerfectMedal size={20} />
                        </span>
                      )}
                      <span className="pf-shelf-time">{g.playtimeSeconds >= 60 ? formatPlaytime(g.playtimeSeconds) : 'Just started'}</span>
                    </button>
                  </li>
                ))}
              </ul>
            </Section>
          )}
        </div>

        <aside className="pf-side">
          <section className="pf-side-block pf-xp-block" aria-label="Experience">
            <div className="pf-xp-line">
              <span className="pf-eyebrow">Experience</span>
              <strong>{nf(xp)} XP</strong>
            </div>
            <span className="pf-xp-bar pf-xp-bar-wide" aria-hidden="true">
              <span style={{ width: `${(lvl.into / lvl.need) * 100}%` }} />
            </span>
            <span className="pf-xp-next">
              {nf(lvl.need - lvl.into)} XP to level {lvl.level + 1}
            </span>
          </section>

          <dl className="pf-facts">
            <Fact label="Games" value={nf(stats.games)} />
            <Fact label="Played" value={nf(stats.played)} />
            <Fact label="Hours" value={nf(hours(stats.seconds))} />
            {achOn && <Fact label="Achievements" value={nf(stats.achievements)} />}
            {achOn && <Fact label="Perfect games" value={nf(stats.perfect)} />}
            <Fact label="Saves backed up" value={nf(stats.backedUp)} />
          </dl>

          <section className="pf-side-block" aria-labelledby="pf-badges-title">
            <h2 id="pf-badges-title" className="pf-side-title">
              Badges <span>{earned.length} of {BADGES.length}</span>
            </h2>
            <ul className="pf-badges">
              {[...BADGES].sort((a, b) => Number(earned.includes(b)) - Number(earned.includes(a))).map((b) => (
                <BadgeItem key={b.id} badge={b} stats={stats} earned={earned.includes(b)} />
              ))}
            </ul>
          </section>
        </aside>
      </div>

      {editing && <EditProfile profile={profile} games={games} earned={earned} onClose={() => setEditing(false)} onSave={(p) => setProfile(p)} />}
    </div>
  )
}

function Section({ title, aside, busy, children }: { title: string; aside?: ReactNode; busy?: boolean; children: ReactNode }) {
  const id = useId()
  return (
    <section className="pf-section" aria-labelledby={id} aria-busy={busy || undefined}>
      <div className="pf-section-head">
        <h2 id={id}>{title}</h2>
        {aside && <span className="pf-section-aside">{aside}</span>}
      </div>
      {children}
    </section>
  )
}

function Fact({ label, value }: { label: string; value: string }) {
  return (
    <div>
      <dt>{label}</dt>
      <dd>{value}</dd>
    </div>
  )
}

function BadgeItem({ badge, stats, earned }: { badge: Badge; stats: Stats; earned: boolean }) {
  const [now, need] = badge.progress(stats)
  const detail = earned ? badge.how : `${badge.how}: ${nf(Math.min(now, need))} of ${nf(need)}`
  return (
    <li className={earned ? 'is-earned' : 'is-locked'} title={detail}>
      <BadgeMedal badge={badge} earned={earned} size={52} progress={now / need} />
      <span className="pf-badge-name">{badge.name}</span>
      <span className="sr-only">{earned ? `Earned. ${badge.how}` : detail}</span>
    </li>
  )
}

function RecentGame({ game, running, achOn, unlocks, onOpen }: { game: Game; running: boolean; achOn: boolean; unlocks: Earned[]; onOpen: (tab?: 'achievements') => void }) {
  const ach = achOn ? game.achievements : null
  const shown = unlocks.slice(0, 6)
  return (
    <li className="pf-recent-game">
      <button className="pf-recent-art" onClick={() => onOpen()} tabIndex={-1} aria-hidden="true">
        <WideArt game={game} />
      </button>
      <div className="pf-recent-text">
        <button className="pf-recent-name" onClick={() => onOpen()}>
          {cleanGameName(game.name)}
        </button>
        <span className="pf-recent-meta">
          {formatPlaytime(game.playtimeSeconds)} on record
          <span aria-hidden="true"> · </span>
          {running ? <span className="pf-recent-live">Playing now</span> : `last played ${formatRelative(game.lastPlayedAt).toLowerCase()}`}
        </span>
      </div>
      {ach && ach.total > 0 && (
        <button className="pf-recent-ach" onClick={() => onOpen('achievements')} title="See the game’s achievements">
          <span className="pf-recent-ach-line">
            <span>Achievements</span>
            <strong>
              {ach.unlocked} <span>of {ach.total}</span>
            </strong>
            {isPerfect(ach) && <PerfectMedal size={16} />}
          </span>
          <span className="pf-bar" aria-hidden="true">
            <span style={{ width: `${(ach.unlocked / ach.total) * 100}%` }} />
          </span>
          {shown.length > 0 && (
            <span className="pf-recent-icons">
              {shown.map(({ a }) => (
                <AchievementIcon key={a.id} gameId={game.id} appId={game.artwork?.appId} achievement={a} />
              ))}
              {ach.unlocked > shown.length && <span className="pf-more">+{ach.unlocked - shown.length}</span>}
            </span>
          )}
        </button>
      )}
    </li>
  )
}

function FavoriteGame({ game, achOn, onOpen }: { game: Game; achOn: boolean; onOpen: () => void }) {
  const ach = achOn ? game.achievements : null
  return (
    <button className="pf-fav" onClick={onOpen} style={{ '--pf-tint': tintOf(game) } as CSSProperties}>
      <WideArt game={game} className="pf-fav-art" />
      <span className="pf-fav-shade" aria-hidden="true" />
      <span className="pf-fav-body">
        <Cover game={game} className="pf-fav-cover" />
        <span className="pf-fav-text">
          <strong>{cleanGameName(game.name)}</strong>
          <span className="pf-fav-facts">
            <span>
              <b>{nf(hours(game.playtimeSeconds))}</b> hours played
            </span>
            {ach && ach.total > 0 && (
              <span>
                <b>{ach.unlocked}</b> of {ach.total} achievements
              </span>
            )}
            {game.lastPlayedAt && <span>Last played {formatRelative(game.lastPlayedAt).toLowerCase()}</span>}
          </span>
        </span>
        {ach && isPerfect(ach) && <PerfectMedal size={30} label="Every achievement earned" />}
      </span>
    </button>
  )
}

function AchievementShowcase({ games, stats, unlocks, loading, onOpen }: { games: Game[]; stats: Stats; unlocks: Earned[]; loading: boolean; onOpen: (gameId: string) => void }) {
  const rarest = unlocks
    .filter((u) => u.a.globalPercent !== null)
    .sort((x, y) => (x.a.globalPercent ?? 100) - (y.a.globalPercent ?? 100))
    .slice(0, 7)
  const latest = [...unlocks].filter((u) => u.a.unlockedAt).sort(byNewest).slice(0, 4)
  const perfect = games.filter((g) => isPerfect(g.achievements))
  const withAch = games.filter((g) => g.achievements && g.achievements.total > 0 && isPlayed(g))
  const average = withAch.length > 0 ? Math.round((withAch.reduce((sum, g) => sum + (g.achievements as { unlocked: number; total: number }).unlocked / (g.achievements as { total: number }).total, 0) / withAch.length) * 100) : 0
  return (
    <div className="pf-ach">
      <div className="pf-ach-figures">
        <Figure value={nf(stats.achievements)} label="Achievements" />
        <Figure value={nf(stats.perfect)} label={stats.perfect === 1 ? 'Perfect game' : 'Perfect games'} />
        <Figure value={`${average}%`} label="Average completion" />
      </div>

      {rarest.length > 0 ? (
        <div className="pf-ach-block">
          <h3 className="pf-eyebrow">Rarest earned</h3>
          <ul className="pf-rare">
            {rarest.map(({ game, a }) => (
              <li key={`${game.id}/${a.id}`}>
                <button onClick={() => onOpen(game.id)} title={`${a.name}: ${a.description} (${cleanGameName(game.name)})`} aria-label={`${a.name}, ${cleanGameName(game.name)}, ${rarityLabel(a.globalPercent) ?? ''}`}>
                  <AchievementIcon gameId={game.id} appId={game.artwork?.appId} achievement={a} />
                  <span className="pf-rare-pct">{rarityLabel(a.globalPercent)?.replace(' of players', '')}</span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      ) : (
        loading && <p className="pf-empty" role="status">Looking through your games…</p>
      )}

      {latest.length > 0 && (
        <div className="pf-ach-block">
          <h3 className="pf-eyebrow">Latest</h3>
          <ul className="pf-latest">
            {latest.map(({ game, a }) => (
              <li key={`${game.id}/${a.id}`}>
                <AchievementIcon gameId={game.id} appId={game.artwork?.appId} achievement={a} />
                <span className="pf-latest-text">
                  <strong>{a.name}</strong>
                  <button className="pf-link" onClick={() => onOpen(game.id)}>
                    {cleanGameName(game.name)}
                  </button>
                </span>
                <span className="pf-latest-when">{formatRelative(a.unlockedAt)}</span>
              </li>
            ))}
          </ul>
        </div>
      )}

      {perfect.length > 0 && (
        <div className="pf-ach-block">
          <h3 className="pf-eyebrow">Perfect games</h3>
          <ul className="pf-perfect">
            {perfect.map((g) => (
              <li key={g.id}>
                <button onClick={() => onOpen(g.id)} title={`${g.name}: every achievement`} aria-label={`${cleanGameName(g.name)}: every achievement`}>
                  <Cover game={g} />
                  <PerfectMedal size={22} />
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  )
}

function Figure({ value, label }: { value: string; label: string }) {
  return (
    <div className="pf-figure">
      <strong>{value}</strong>
      <span>{label}</span>
    </div>
  )
}

function NamePrompt({ games, onSave }: { games: Game[]; onSave: (name: string) => void }) {
  const [name, setName] = useState('')
  const [profile] = useProfile()
  const scene = useMemo(() => sceneOf(profile, games), [profile, games])
  const clean = cleanName(name)
  const submit = (e: FormEvent) => {
    e.preventDefault()
    if (clean) onSave(clean)
  }
  return (
    <div className="page profile pf-welcome-page" style={pageVars(profile.theme, scene)}>
      <ProfileScene scene={scene} />
      <form className="pf-welcome" onSubmit={submit}>
        <span className="pf-eyebrow">Your profile</span>
        <h1>What should we call you?</h1>
        <p>Just a name: no account, no sign-in. Your level, badges and the look of this page come from the games you play.</p>
        <Field label="Name">
          <input type="text" value={name} onChange={(e) => setName(e.target.value)} maxLength={NAME_MAX} autoFocus placeholder="Your name" />
        </Field>
        <button className="btn btn-primary" type="submit" disabled={!clean}>
          Create profile
        </button>
      </form>
    </div>
  )
}

/** Played games first, then those with art of their own (they make the better avatar or background), then by name. */
function pickOrder(games: readonly Game[], has: (g: Game) => boolean): Game[] {
  return [...games].sort((a, b) => Number(isPlayed(b)) - Number(isPlayed(a)) || Number(has(b)) - Number(has(a)) || a.name.localeCompare(b.name))
}

type Tab = 'basics' | 'avatar' | 'frame' | 'background' | 'theme'

function EditProfile({ profile, games, earned, onClose, onSave }: { profile: Profile; games: Game[]; earned: Badge[]; onClose: () => void; onSave: (p: Partial<Profile>) => void }) {
  const [draft, setDraft] = useState<Profile>(profile)
  const [tab, setTab] = useState<Tab>('basics')
  const change = (patch: Partial<Profile>) => setDraft((d) => ({ ...d, ...patch }))
  const name = cleanName(draft.name)
  const save = () => {
    if (!name) return
    onSave({ ...draft, name })
    onClose()
  }
  const avatarGames = useMemo(() => pickOrder(games, (g) => Boolean(g.coverFile || g.artwork?.cover)), [games])
  const backgroundGames = useMemo(() => pickOrder(games, (g) => Boolean(g.artwork?.hero || hasArt(g))), [games])
  const scene = useMemo(() => sceneOf(draft, games), [draft, games])
  const gamesScene = useMemo(() => sceneOf({ ...draft, background: { kind: 'games' } }, games), [draft, games])
  const sameAvatar = (a: AvatarChoice) => (a.kind === 'game' ? draft.avatar.kind === 'game' && draft.avatar.gameId === a.gameId : draft.avatar.kind === a.kind)
  const [photoError, setPhotoError] = useState<string | null>(null)
  const [reading, setReading] = useState(false)
  const choosePhoto = async (file: File | undefined) => {
    if (!file) return
    setPhotoError(null)
    setReading(true)
    try {
      const photo = await pictureToPhoto(file)
      change({ photo, avatar: { kind: 'photo' } })
    } catch (e) {
      setPhotoError(e instanceof Error ? e.message : 'That picture could not be used.')
    } finally {
      setReading(false)
    }
  }
  const tabs: [Tab, string][] = [
    ['basics', 'Name & showcase'],
    ['avatar', 'Avatar'],
    ['frame', 'Frame'],
    ['background', 'Background'],
    ['theme', 'Colour']
  ]
  const locked = (unlock: { badge: Badge['id'] } | null) => (isUnlocked(unlock, earned) ? null : badgeById(unlock?.badge ?? null))
  const featured = badgeById(draft.featuredBadge)
  const ids = useId()
  const onTabKey = (e: KeyboardEvent<HTMLDivElement>) => {
    const at = tabs.findIndex(([id]) => id === tab)
    let next = at
    if (e.key === 'ArrowRight') next = (at + 1) % tabs.length
    else if (e.key === 'ArrowLeft') next = (at - 1 + tabs.length) % tabs.length
    else if (e.key === 'Home') next = 0
    else if (e.key === 'End') next = tabs.length - 1
    else return
    e.preventDefault()
    const id = (tabs[next] as [Tab, string])[0]
    setTab(id)
    document.getElementById(`${ids}tab-${id}`)?.focus()
  }

  return (
    <Modal
      title="Edit profile"
      size="wide"
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button className="btn btn-primary" onClick={save} disabled={!name}>
            Save
          </button>
        </>
      }
    >
      <div className="pf-editor" style={pageVars(draft.theme, scene)}>
        <div className="pf-preview" role="group" aria-label="Preview">
          <ProfileScene scene={scene} />
          <ProfileAvatar profile={{ ...draft, name: name || '?' }} games={games} size={72} />
          <span className="pf-preview-id">
            <strong>{name || 'Your name'}</strong>
            {featured && earned.includes(featured) && <span>{featured.name}</span>}
          </span>
        </div>

        <div className="pf-tabs" role="tablist" aria-label="Profile parts" onKeyDown={onTabKey}>
          {tabs.map(([id, label]) => (
            <button key={id} type="button" role="tab" id={`${ids}tab-${id}`} aria-selected={tab === id} aria-controls={`${ids}panel`} tabIndex={tab === id ? 0 : -1} className={tab === id ? 'is-on' : ''} onClick={() => setTab(id)}>
              {label}
            </button>
          ))}
        </div>

        <div className="pf-pane" role="tabpanel" id={`${ids}panel`} aria-labelledby={`${ids}tab-${tab}`}>
          {tab === 'basics' && (
            <>
              <Field label="Name" hint="The only thing your profile goes by.">
                <input type="text" data-autofocus value={draft.name} onChange={(e) => change({ name: e.target.value })} maxLength={NAME_MAX} />
              </Field>
              <Field label="Showcase game" hint="The game shown large on your profile.">
                <select value={draft.favoriteGame ?? ''} onChange={(e) => change({ favoriteGame: e.target.value || null })}>
                  <option value="">Most played</option>
                  {pickOrder(games, () => false).map((g) => (
                    <option key={g.id} value={g.id}>
                      {g.name}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label="Featured badge" group hint={earned.length === 0 ? 'Earn a badge to feature it beside your level.' : 'Shown beside your level.'}>
                <div className="pf-choices pf-choices-badges">
                  <Choice on={draft.featuredBadge === null} onPick={() => change({ featuredBadge: null })} label="None">
                    <span className="pf-none" />
                  </Choice>
                  {earned.map((b) => (
                    <Choice key={b.id} on={draft.featuredBadge === b.id} onPick={() => change({ featuredBadge: b.id })} label={b.name}>
                      <BadgeMedal badge={b} earned size={48} />
                    </Choice>
                  ))}
                </div>
              </Field>
            </>
          )}

          {tab === 'avatar' && (
            <>
              <p className="pf-pane-note">A picture of your own, your initial, or the cover of a game. Games you have played come first.</p>
              <Field label="Your picture" group hint="Square crop from the centre; kept on this PC only." error={photoError}>
              <div className="pf-photo-row">
                <label className={`btn${reading ? ' is-busy' : ''}`}>
                  <Icon name="image" /> {draft.photo ? 'Choose another picture…' : 'Upload a picture…'}
                  <input
                    type="file"
                    className="sr-only"
                    accept="image/png,image/jpeg,image/webp,image/gif,image/bmp,image/avif"
                    onChange={(e) => {
                      void choosePhoto(e.target.files?.[0])
                      e.target.value = ''
                    }}
                    disabled={reading}
                  />
                </label>
                {draft.photo && (
                  <button type="button" className="btn btn-quiet" onClick={() => change({ photo: null, avatar: draft.avatar.kind === 'photo' ? { kind: 'monogram' } : draft.avatar })}>
                    Remove picture
                  </button>
                )}
                {reading && (
                  <span className="pf-pane-note" role="status">
                    Reading the picture…
                  </span>
                )}
              </div>
              </Field>
              <div className="pf-choices pf-choices-avatars">
                {draft.photo && (
                  <Choice on={sameAvatar({ kind: 'photo' })} onPick={() => change({ avatar: { kind: 'photo' } })} label="Your picture">
                    <ProfileAvatar profile={{ ...draft, avatar: { kind: 'photo' } }} games={games} size={60} frame="none" />
                  </Choice>
                )}
                <Choice on={sameAvatar({ kind: 'monogram' })} onPick={() => change({ avatar: { kind: 'monogram' } })} label="Initial">
                  <ProfileAvatar profile={{ ...draft, name: name || '?', avatar: { kind: 'monogram' } }} games={games} size={60} frame="none" />
                </Choice>
                {avatarGames.map((g) => (
                  <Choice key={g.id} on={sameAvatar({ kind: 'game', gameId: g.id })} onPick={() => change({ avatar: { kind: 'game', gameId: g.id } })} label={cleanGameName(g.name)}>
                    <ProfileAvatar profile={{ ...draft, avatar: { kind: 'game', gameId: g.id } }} games={games} size={60} frame="none" />
                  </Choice>
                ))}
              </div>
            </>
          )}

          {tab === 'frame' && (
            <>
              <p className="pf-pane-note">Some frames are earned with badges.</p>
              <div className="pf-choices pf-choices-frames">
                {FRAMES.map((f) => (
                  <Choice key={f.id} on={draft.frame === f.id} onPick={() => change({ frame: f.id })} label={f.label} lockedBy={locked(f.unlock)}>
                    <ProfileAvatar profile={{ ...draft, name: name || '?' }} games={games} size={60} frame={f.id} />
                  </Choice>
                ))}
              </div>
            </>
          )}

          {tab === 'background' && (
            <>
              <p className="pf-pane-note">Made from the games you play most, or the banner of one game.</p>
              <div className="pf-choices pf-choices-backgrounds">
                <Choice on={draft.background.kind === 'games'} onPick={() => change({ background: { kind: 'games' } })} label="Your games">
                  <span className="pf-bg-swatch">
                    <ProfileScene scene={gamesScene} />
                  </span>
                </Choice>
                <Choice on={draft.background.kind === 'wash'} onPick={() => change({ background: { kind: 'wash' } })} label="Plain">
                  <span className="pf-bg-swatch">
                    <ProfileScene scene={{ mode: 'wash', lead: null }} />
                  </span>
                </Choice>
                {backgroundGames.map((g) => (
                  <Choice key={g.id} on={draft.background.kind === 'game' && draft.background.gameId === g.id} onPick={() => change({ background: { kind: 'game', gameId: g.id } })} label={cleanGameName(g.name)}>
                    <WideArt game={g} className="pf-bg-swatch" />
                  </Choice>
                ))}
              </div>
            </>
          )}

          {tab === 'theme' && (
            <>
              <p className="pf-pane-note">The colour of your level, bars and plain background.</p>
              <div className="pf-choices pf-choices-themes">
                {THEMES.map((t) => (
                  <Choice key={t.id} on={draft.theme === t.id} onPick={() => change({ theme: t.id })} label={t.label} lockedBy={locked(t.unlock)}>
                    <span className="pf-theme-swatch" style={themeVars(t.id)} />
                  </Choice>
                ))}
              </div>
            </>
          )}
        </div>
      </div>
    </Modal>
  )
}

/** One option in a picker: its picture and name; a locked one says which badge unlocks it. */
function Choice({ on, onPick, label, lockedBy, children }: { on: boolean; onPick: () => void; label: string; lockedBy?: Badge | null; children: ReactNode }) {
  return (
    <button type="button" className={`pf-choice${on ? ' is-on' : ''}${lockedBy ? ' is-locked' : ''}`} aria-pressed={on} disabled={Boolean(lockedBy)} onClick={onPick} title={lockedBy ? `Earn “${lockedBy.name}”: ${lockedBy.how.toLowerCase()}` : label}>
      <span className="pf-choice-art">
        {children}
        {lockedBy && (
          <span className="pf-choice-lock">
            <Icon name="lock" size={14} />
          </span>
        )}
      </span>
      <span className="pf-choice-label">{label}</span>
      {lockedBy && <span className="sr-only">{`Locked. Earn “${lockedBy.name}”: ${lockedBy.how.toLowerCase()}`}</span>}
    </button>
  )
}
