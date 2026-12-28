# Google Cloud setup

What the Google Cloud project behind Shuttle needs. One project serves every Google feature; each feature adds an API and, for the ones that act for a person, an OAuth scope. Keep the scope list as small as the shipped features need, because every sensitive or restricted scope widens Google's verification.

## In use now: Calendar

| Need | Value |
| --- | --- |
| API to enable | **Google Calendar API** (`calendar-json.googleapis.com`) |
| OAuth client | **Desktop app**, with PKCE on a `127.0.0.1` loopback redirect. See [calendar.md](calendar.md#setting-up-google-sign-in). |
| Scopes asked | `openid`, `email`, `calendar.events`, `calendar.calendarlist.readonly`; or `calendar.readonly` when read-only access is chosen |
| Where the client lives | `.env` (`SHUTTLE_GOOGLE_CLIENT_ID`, `SHUTTLE_GOOGLE_CLIENT_SECRET`); CI repository variable `GOOGLE_CLIENT_ID` and secret `GOOGLE_CLIENT_SECRET` |

`calendar.events` is a sensitive scope: while the consent screen is in **Testing** the sign-in expires after 7 days and only listed test users can sign in. Publishing to production needs Google's OAuth verification (privacy policy URL, homepage, a demo video of the scope in use). `PRIVACY.md` already describes what the calendar stores.

## Planned: Meet, Keep and Maps

These are not built. This is what each will need, so the project can be prepared once.

### Google Meet

- **Meeting links in events need no extra API.** The Calendar API creates a Meet link when an event is inserted with `conferenceData.createRequest` and `conferenceDataVersion=1`; the existing `calendar.events` scope covers it. Shuttle already shows a Join button for any Meet link it finds.
- **Meet REST API** (`meet.googleapis.com`) is only for creating a standalone meeting space, or reading who joined and recordings or transcripts after the fact.
  - `meetings.space.created`: create spaces and manage the ones Shuttle created. Not sensitive.
  - `meetings.space.readonly`: read any space, conference record and participant. Sensitive.
  - Recordings and transcripts live in Drive, so reading them also needs the Drive API and a Drive scope, and those are restricted. Leave that out unless a feature needs it.

### Google Keep

- **Google Keep API** (`keep.googleapis.com`), scopes `keep` and `keep.readonly`.
- **Limitation to settle before building:** Google offers the Keep API to Google Workspace accounts only, and it is set up for an administrator to authorise it for the domain (service account with domain-wide delegation). It does not work for personal `@gmail.com` accounts. Check the current Keep API documentation before promising Keep notes to everyone; a personal-account fallback may mean no Keep link at all.
- Shuttle's own per-chat notes and todos remain the default, so Keep is an optional bridge and not a dependency.

### Google Maps

Maps Platform uses an **API key**, not OAuth, and needs a **billing account** on the project (there is a free monthly allowance per SKU, then pay as you go).

- **Places API (New)** (`places.googleapis.com`): place search and autocomplete for an event's Location field, and place details for a shared location card.
- **Geocoding API** (`geocoding-backend.googleapis.com`): address to coordinates and back.
- **Maps Static API** (`static-maps-backend.googleapis.com`): a small map image on a location card. Lighter than a live map.
- **Routes API** (`routes.googleapis.com`): travel time, for "leave by" reminders.
- **Time Zone API** (`timezone-backend.googleapis.com`): time zone for a place, for events on another zone.
- **Maps JavaScript API / Maps Embed API**: only if a live interactive map is wanted. It loads a heavy script into the WebView, which goes against the resource budget in the [roadmap](roadmap.md). Prefer static images, and "Open in Maps" links, which need no API at all and are what the calendar does today.

A key shipped inside a desktop app can be extracted, and desktop apps cannot use HTTP-referrer restrictions. Either restrict the key to the specific APIs above and set a quota cap and budget alert, route the requests through a small Shuttle-controlled proxy, or let each person paste their own key. Decide before shipping a key in release builds.

## Console checklist

1. Create one project, with billing linked only once Maps is wanted.
2. Enable: Google Calendar API now; Meet REST API, Keep API, Places API (New), Geocoding API, Maps Static API, Routes API and Time Zone API when their features start.
3. OAuth consent screen (External). Add the scopes above only as each feature ships. Add test users while in Testing.
4. Create an OAuth client of type **Desktop app**.
5. Create a Maps API key, restricted to the Maps APIs in use, with a quota cap and budget alert.
6. Set `GOOGLE_CLIENT_ID` (variable) and `GOOGLE_CLIENT_SECRET` (secret) in the repository, and the Maps key the same way once it exists.
7. Submit for verification before general release.

## Gmail

[Email setup](email.md) uses the Gmail API with a separate consent request for `openid`, `email`, `profile` and `https://www.googleapis.com/auth/gmail.modify`. Enable the Gmail API and include the restricted `gmail.modify` scope in the app verification process. The OIDC scopes read the signed-in address and profile photo for Shuttle's sidebar avatar; they need no extra Google Cloud API.

Drive file access and Contacts are outside this integration. If the lightweight office suite later imports from Drive, the narrow `drive.file` scope is the one to use.
