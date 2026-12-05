import '../fonts.css'
import '../styles/tokens.css'
import './overlay.css'
import { createRoot } from 'react-dom/client'
import { Popups } from './Popups'

// No StrictMode here: its doubled effects would take (and show) the waiting pop-ups twice.
createRoot(document.getElementById('root') as HTMLElement).render(<Popups />)
