# Building Interiors

Look inside a building: rest the mouse on it and its wall or roof opens. Pictures, people and the idea are from
**Crusader Building Interiors** by Lionbanner (https://zoltron-tech.github.io/lionbanner/), used with his permission.

This folder is a package of its own. It holds **code only, nothing of his**: the app downloads his release zip from his
GitHub page (or imports the one the player has), checks it and converts it on the player's computer into
`<player folder>/Mods/Interiors/`. Deleting that folder removes the mod.

| File | What |
|---|---|
| `src/source.rs` | his zip: the pictures and tables out of the DLL inside it |
| `src/pack.rs` | converts them once: one picture sheet + one table; loads them again |
| `src/sets.rs` | 29 buildings, three of them with two pictures: which game sprites, how big, what hides |
| `src/rooms.rs` | which room is open, how far, and what to draw. `World` is all it sees of the game |

The viewer's side is one file, `viewer/src/rooms.rs`. Rooms are only drawn: no rule, save or LAN game knows of them.

Taken over: all 29 buildings from every side, both states of the gatehouses, people at work, fires.
Not taken over: stores and their bonuses, goods heaps, damage, swaying cloth and lamps (they hang still), smoke, sounds,
light at night, councillors and feasts. How his files are built: `docs/lionbanner/Interiors.md`.
