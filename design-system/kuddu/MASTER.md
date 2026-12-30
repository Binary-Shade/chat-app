# Kuddu Chat design system

The home screen follows the user's written reference: white, monochrome, spacious, thin outline
icons. The values live in `app/app.forma`; this file says how to use them.

## Colour

- Name a token in the app. A state block such as `:active` or `::backdrop` takes the literal.
- The app is light only (`color-scheme="light"` on the root).
- Home screen: `home.*` tokens. Black is the interactive colour. Blue is only for unread badges
  (`badge.fill`) and read receipts (`receipt.read`).
- Chat screen: your bubbles are black (`home.button`), incoming ones light grey (`home.field`).
- Red (`text.danger`) is only for errors and Log out.

## Type

Plus Jakarta Sans (SIL Open Font License), one variable file in `app/assets/fonts/`, through the
`family.ui` token. Home: 21 titles, 15.5 names, 13 story names, 12 previews, 11.5 times.

## Home screen

`app/home.contract`. Header (app name, search), stories (72 avatars, 13 apart, a dashed add
button first), "Chats" with a More menu, then rows 86 high with a 48 avatar, no separators,
`HH:mm` times and round unread badges. Two ticks before a preview mean you sent it: grey for
sent or delivered, blue for read.

The bottom bar floats over a white fade: home, a 176 by 44 black "New Chat" pill, profile.
New Chat opens a white card above a Cancel button in the pill's place, over a blurred page.

## Profile screen

`app/profile.contract`. A centred 96 picture with a black camera badge, name and email, then rows
60 high: thin icon, title, grey value and chevron, no separators. Log out is `text.danger`.

## Icons

Outline SVG paths from Lucide (ISC licence) through the `Icon` component. An icon button has an
`aria-label`.

## Chat screen

`app/chat.contract`. Your bubbles are on the right, theirs on the left, at most 80% wide, with
one tighter corner on the sender's side. Each bubble shows its time, and yours its status in
words. A failed message has a retry row in `text.danger`. The message box grows to 140 high;
Send is grey and disabled while it is empty.

## Forms

`app/ui.contract` holds the shared pieces: a 52 high grey rounded field, a 48 high black pill
button, a header with a back arrow, and a red line of error text above the button. Sign in, sign
up, new contact, new community and stories are built from them.

## Loading and offline

Chats show grey placeholder rows while they arrive. Offline shows a grey banner with Retry, and
a message sent then fails with its own retry. "Preview offline" in the More menu shows both.

## Dark mode

The app follows the phone. Every colour is a `light-dark()` token in `app/app.forma`; the black
pill buttons and your own bubbles turn near-white.

## More menu

The three dots open a small centred dialog over a lightly blurred page (`Soft`, 4px). New Chat
keeps its stronger blur (`Backdrop`, 10px). Both use `popover="manual"`, without which Android
draws a bottom sheet.

## Details, refresh and history

A tap on the name in a chat opens contact or community details. The chat list pulls to refresh,
and a chat loads older messages at its top (mock history for Maya only). "Preview load error"
in the More menu shows the full-screen error.

## Times and stories

Every time is 24-hour. The chat list shows the newest message's time if it is from today, else
"Yesterday" or the weekday. A story in the row opens a full card with its text in one of three
dark `story.*` colours, closes after 5 s and has a Reply button.

## Contrast

Timestamps (`home.time`) and badge numbers meet 4.5:1, and the grey "sent" ticks 3:1. The badge
blue is `#1a73d1`, darker than the home spec's `#3498f5`, which gave white numbers only 3:1.

## Pictures

Mock profile pictures are 256 pixel squares in `app/assets/avatars/`, supplied by the user.
