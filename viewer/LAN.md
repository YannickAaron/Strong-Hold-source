# How to play with others: local network and internet

Two Macs on the same Wi-Fi / network, or two copies of the app on one Mac for testing.

1. **Every Mac needs** the same build of this app and the game installed in CrossOver (the maps are read from there).
2. **Host:** Main menu → **Multiplayer** → **Host a game**. The lobby opens (same screen as Skirmish). Pick the map, add
   AI lords, teams, options. Wait until the other players' names show up in the player list.
3. **Other players:** Main menu → **Multiplayer**. The host's game shows up under "Games on your network" within a few
   seconds — click it. Not there? Type the host's address under **Or join by address** (e.g. `192.168.1.20`) → **Join**.
   You see the host's lobby; only the host can change it.
4. **Host clicks Play** (the hand bottom right). All games load and start together.

## Over the internet: invite codes

Nothing to install, no account, no router settings. Every player needs the same version of the app.

1. **Host:** open a lobby as above (a co-op trail lobby works too) and click **Invite friends**. After a second or two
   the button says **Code copied**: paste it into a message to your friends. Another click copies it again.
2. **Friends:** Main menu → **Multiplayer** → **Paste invite code** (or ⌘V there). The whole message may be in the
   clipboard, the app finds the code in it.
3. One code serves everybody, up to 8 lords plus spectators. It also brings back a player who dropped out, and lets others
   watch. It ends with its game. **Whoever has the code can join**: share it like a door key.

What differs from the local network:
- Hover the ping: **online** = a direct connection between the two computers. **online, through a relay** = the routers did
  not allow that, a server in between passes the (encrypted) data on. That plays well too, but a player who joins a running
  or loaded game then waits about 20 seconds, everybody with him.
- **The host quits or loses the internet:** the guests can't reach each other, so nobody takes over. The game tries for 20
  seconds, then every player has the match as a save ("<map> online-…") and one of them hosts it again: **Load** (the key icon) in
  the lobby, and a new code. Who hosts his own save gets his own castle back.
- **iPhone / iPad:** an app in the background loses the connection after a few seconds and has to come back by the code.

Behind it: [iroh](https://www.iroh.computer) (MIT / Apache-2.0), built into the app (`src/online.rs`). The plan and all
measurements: [docs/INVITE_CODES.md](../docs/INVITE_CODES.md).

## Both

Save and load: save as usual (⌘S, Save Game or F5; in a LAN game the game keeps running meanwhile). A LAN game saves as
a multiplayer save (`.msv`, like the original). Later the host opens a lobby with the same number of players, clicks
**Load** (the key icon) in the lobby, which lists only multiplayer saves, picks one, then Play. Players take the save's
human castles in order; the host gets that of the player who saved.

During the game
- **Chat:** press Return (or keypad Enter), type, Return sends it to everyone; Escape closes the line. The last 5
  messages show at the top left for 20 s.
- **Pause:** P pauses the game for everyone ("Game Paused - <name>"); P again (any player) resumes. Each player can
  pause 3 times per game. (The original has no pause in multiplayer; this is ours.)
- The game runs at the host's speed; if a player is slower, all wait.
- The game adapts its input delay to the network: on a good network orders take effect after ~0.1–0.2 s.
- **Ping:** top centre, your round trip in ms (a player's to the host; the host's to the slowest player): green under
  80 ms, yellow under 200 ms, red above. Hover it for each player's ping and the input delay.
- If the other player is slow, your game waits: "Communication delay. Waiting for other players." (and the window
  title says "waiting for <name>").
- **A player drops out:** everyone waits up to 30 s ("waiting for player N to come back"). They rejoin from
  Multiplayer — the game shows **rejoin**. Not back in time: their castle is removed and the rest play on.
- **The host quits:** after a few seconds another player becomes the host and the game goes on (local network only).
- **Watch a game:** a running game shows **watch** in the Multiplayer list; click it to spectate.
- **Desync** (the games no longer match — a bug): the host repairs it automatically (window title "resync after …",
  a short pause). If the repair fails the game stops with "Desync at tick …": please report the message.

If the game does not show up
- macOS may ask "accept incoming network connections?" for the app — click Allow (on every Mac).
- Ports: UDP 47777 (finding games) and TCP 47778 (the game). All Macs must be on the same network (no guest Wi-Fi).
- Two copies on one Mac: start the host first; the second copy finds it the same way.
