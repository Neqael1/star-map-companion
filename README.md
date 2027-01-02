# Star Map Companion

A local Rust flight planner for Star Citizen hauling and delivery contracts. It opens in a browser and supports a schematic overview and individual charts of Stanton, Pyro, and Nyx.

This is an independent project. It is neither endorsed nor supported by Roberts Space Industries (RSI) or Cloud Imperium Games.

## Install

Download the archive for your operating system from [GitHub Releases](https://github.com/Neqael1/star-map-companion/releases).

- **Windows (x86-64).** Extract the ZIP and launch `star-map-companion.exe`.
- **Linux (x86-64).** Extract the archive and run `./star-map-companion`, or run `./install.sh` to add it to your application menu. The tray uses a desktop with StatusNotifierItem support, such as KDE, Waybar with its tray enabled, or GNOME with AppIndicator support.

The app opens in your default browser and keeps running in the system tray when the browser closes. Use **Open Companion** in the tray to reopen it or **Quit** to stop it. Launching the app again while it is running also reopens the page. The desktop page is available at <http://127.0.0.1:4173>. Set `STAR_MAP_PORT` before launching to use a different port. Run with `--no-tray` for a server-only session.

### Updates

The app asks GitHub for a newer release shortly after it starts and every few hours after that. A new version is downloaded in the background, checked against the SHA-256 that GitHub publishes for it, and used the next time the app starts. It never restarts by itself. Restarting keeps your plan, but phones have to pair again. When one is ready, the update button at the top gets a red dot, a short message says so once, and the button offers **Restart now**. Turn off **Install updates automatically** there to be told about updates without installing them. The version you had before is kept beside the app with `.previous` in its name.

If the app can't write to its own folder, it links to the release page instead. Set `STAR_MAP_NO_UPDATE=1` to turn update checks off. To go back a version, turn automatic updates off first. If the app is ever missing after a power cut during an update on Windows, rename `star-map-companion.previous.exe` back to `star-map-companion.exe`. Versions up to 0.5.0 can't update themselves, so install the next one by hand.

## Find your way around

The **flight plan** shows your next stop and the whole route. In a wide window it stays open on the left, beside one of five views: **Map**, **Cargo**, **Missions**, **Earnings**, and **Status**. In a narrower window it is a tab of its own, and on a phone the tabs are along the bottom. In the flight plan and on box outlines, green means loading and orange means unloading.

## Plan a route

In **Missions**, choose **Add mission** to enter pickups, deliveries, or both. For cargo you already have aboard, enter only the delivery. Tick the missions you want on the route, or use the checkbox above the list for all of them. Your choices are saved with the queue. Removing a mission or marking a stop complete can be undone from the message that follows, or with Ctrl+Z while it is showing.

Set **Start** and **Finish** at either end of the flight plan. Type a location name or alias in a pickup or delivery field, then choose a suggestion. Suggestions show the system to distinguish similarly named locations. Pickups and deliveries you can handle on one visit share a numbered map marker and a checklist in the flight plan. Open a stop to see its cargo. Use **Mark stop complete** when everything there is handled, or **Done** on a single job for a partial stop. The planner keeps visits separate when cargo dependencies require a return trip.

For an intersystem stop, the flight plan picks a gate using the current and next cargo stop's systems. It prefers a direct crossing when one is available. **Confirm jump** moves the planner to the paired arrival gate and recalculates the route. A gateway station is a separate cargo location beside its jump point. A delivery to the station does not itself require a jump. **Copy name** puts the next waypoint on the clipboard for the in-game map search. [Nyx Gateway station and jump point](https://starcitizen.tools/Nyx_Gateway_%28Pyro%29)

For a surface stop, the flight plan shows the host planet, moon, or asteroid after any required jump gates. **Confirm approach** advances the planner to that body while leaving the cargo stop pending. The planet approach is skipped if the starting location is already the host body or another outpost on it.

Levski is a landing zone on the asteroid Delamar in Nyx. Routes to the hub use Levski's own quantum beacon after any required jump. [RSI Traveler’s Guide to Nyx](https://robertsspaceindustries.com/en/comm-link/transmission/20856-Travelers-Guide-To-The-Galaxy-Nyx)

The map arrows follow the numbered cargo visits and show the departure and arrival gates for system crossings. Drag the map to pan, and scroll or pinch to zoom. The fit button frames the route again. **Show on map** in the flight plan centers a stop in its system chart. Select a place on the map to start or finish there.

Choose a **Finish** in the flight plan to end at a specific station or outpost after the cargo stops. The optimizer includes the cost and jumps of getting there. A final destination can also be used on its own to plot a trip without cargo.

## Use a phone or tablet

On the computer running the companion, choose **Phone** and **Start phone sharing**. Scan the code from a phone or tablet on the same trusted local network. The QR code pairs that browser with the companion. Every paired device shows the same live plan as the computer: complete a stop, add a mission, or move cargo on one and the others follow within a moment. Changes made while a device is out of reach are kept and combined with the rest when it reconnects. What you are looking at, such as the open view or the selected bay, stays separate on each device. Paired devices also receive telemetry from the game computer. **Stop sharing** closes mobile access. If the address shown is for the wrong network, set `STAR_MAP_LAN_IP` to the computer's private IPv4 address before starting the companion.

## Connect game telemetry

1. Run the companion on the same computer as Star Citizen and load into the Persistent Universe.
2. Enable **Game Telemetry** in **Options → Comms, FOIP, VR & Head Tracking**. Copy the **Game Telemetry Passphrase**.
3. Open the game connection at the top right (**Connect game**) on the game computer and connect. The Rust background app keeps the connection running even when the browser closes. **Remember it on this computer** uses the operating system's credential store so the companion can reconnect after a restart. If the store is unavailable or the checkbox is clear, the passphrase is kept in memory for the life of the background app. Use **Pause updates** to pause the connection or **Forget passphrase** to clear the credential.
4. The companion adds hauling contracts it finds in the local log without in-game tracking or a telemetry connection. Telemetry supplements the currently tracked contract when it exposes additional objective text. New imports start unchecked. Check the missions you want to route and use **Edit stops** to fill missing locations.

**Follow my location in game** is on by default. The companion replans from the latest recognized station, outpost, body, or jump point. When you reach the first cargo stop, the flight plan says so, names the following destination, and keeps the current cargo jobs visible. Use **Mark stop complete** when you've handled them. An arrival alone leaves those actions pending. To plan from a different location, choose a starting point manually or turn off **Follow my location in game**. [RSI ActorLocation](https://developers.robertsspaceindustries.com/sc/sdk/5.0.0/api/sc-game-telemetry-v1/messages/actorlocation/)

The SDK exposes the currently tracked contract, its counts, and one localized HUD objective at a time. The companion uses the objective, contract title, and explicit system names to identify cargo stops. If a name such as **Nyx Gateway** could refer to several stations and the mission doesn't say which system, choose the exact stop with **Edit stops**. Contracts are matched by definition, title, giver, and end time when available. Identical untimed contracts can share a queue entry because the SDK does not provide an instance ID. [RSI Telemetry API](https://developers.robertsspaceindustries.com/sc/sdk/5.0.0/telemetry/) · [Contract details](https://developers.robertsspaceindustries.com/sc/sdk/5.0.0/api/sc-game-telemetry-v1/messages/contractdetails/)

The client defaults to `127.0.0.1:2942`. Set `STAR_MAP_TELEMETRY_PORT` to use an alternate local port for testing.

## Pickup locations

Each mission can have several pickups and deliveries. Use **Another pickup**, **Another delivery**, or **Fill in from contract text** to add stops. The route plans outstanding pickups before that mission's deliveries, and records completion separately at each destination.

The flight plan lists the mission, commodity, and quantity for each pickup or delivery when those details are available in the game objective. Use **Edit stops** to fill missing cargo. Enter one item per line, such as `24 SCU of Carbon`. Cargo with a name or a box count can appear in the checklist while its SCU amount is still unknown.

## Plan cargo loading

Select your ship in **Cargo**, or leave **Use the ship I'm flying** on and let the game connection choose it when you take the controls. If cargo is recorded aboard another ship, the app asks before switching. A ship you choose yourself stays chosen until you fly a different one. The game may not say which module a ship has: choose the RSI Galaxy or the Aurora Mk II with its cargo module yourself, and it stays chosen for that ship, also as its hologram under **Status**. If the game does say that there is another module, the app doesn't keep yours.

With a ship selected, the route never collects more than it can carry when an order that manages this can be found. Follow each pickup's suggested bay assignments in the flight plan. Each assignment includes the commodity, SCU, and delivery stop, and the delivery shows which bays to unload. The bay list shows assigned cargo currently aboard and what the next stop changes. The plan frees space after each delivery and flags cargo whose destination, amount, or capacity needs review. Mark a pickup complete to keep its bay assignments as the route updates.

Choose from 103 flyable ships and ground vehicles with a cargo grid. Assignments use the known SCU volumes of selected missions and respect each grid's size and container limits. Check actual container sizes, grid fit, and other cargo aboard before loading.

Grid data comes from [sc-cargo.space](https://github.com/sccargospace/sc-cargo.space) (MIT), checked against Star Citizen 4.10.3 game data. `scripts/import-cargo-ships.mjs` rebuilds `data/cargo-ships.json` and lists every correction and every ship left out: concepts, the Galaxy with its medical module, and the F7C Hornet Mk I. Every ship has a hull model and named bays, with each grid at its real mount point. The Hull series is shown with its cargo arms extended, the Constellation Mk V Centaurus with its cargo deck lowered, and the Retaliator, MPUV-T, and one of the two entries each for the Aurora Mk II and the Galaxy with their cargo modules fitted. The Galaxy's 792 SCU with the cargo module include the 216 SCU on its cargo lift. `scripts/import-ship-model.py` builds these from an installed copy of the game (5.0) and writes a simplified GLB with a `cargogrid_*` node per grid. Box limits come from the game files too. Where those leave a grid at the 1 SCU placeholder, the limit comes from sc-cargo.space.

`data/hulls.json` lists every flyable and drivable vehicle, with or without a cargo grid: its name, maker, game classes, hull model, shield sides, and size. Editions that only differ in paint or fitted parts are classes of one hull, and variants whose shapes are nearly the same share a model file. Shield sides come from the game's own data. The size is measured on the model in the pose it's shown in, because the game's stated dimensions are often far off. To add a vehicle, write its entry, then run `scripts/import-ship-model.py` with its id and once more with `--facts`. The app embeds every file in `web/models` on its own. All hulls are simplified from the game's models, which belong to Cloud Imperium Games.

If you put cargo somewhere else, choose **Move** beside it in the bay list, or **Change bay** in the flight plan. Pick the bay, or enter how much is in each when it is spread out. The rest of the plan is arranged around it. **Let the planner choose** goes back to the suggestion. The game doesn't report which bay cargo is in, so the app relies on what you tell it.

Use **Enter boxes** beside a pickup when the log lacks its quantities or you want a grid-fit check. The resource field suggests commodities found in the mission. Enter counts for the box sizes you have, and choose the delivery if the mission has several. The planner tries to keep the boxes in one bay, then tries several bays using whole boxes. It checks each grid's dimensions and the bay's size limit with boxes kept upright. Cargo entered as SCU alone uses a volume estimate. [Standard container dimensions](https://versetoolkit.com/cargo/)

Open **Box layout** on a pickup or delivery to highlight that job's boxes. Choose a bay and stack level, then select a box to see its resource, mission, delivery, and numbered grid position. Other cargo with known box positions stays visible for reference. The grid button beside each bay in **Cargo** shows the assigned cargo already aboard. Enter box counts to see exact grid cells for an estimated SCU load.

The **Cargo** view shows the selected ship as a translucent 3D hologram around the cargo grids. Choose a bay in the list for a close-up, and **Level** to look inside a stack. Choose the bay again to see the whole ship. Drag to rotate and scroll to zoom. Shift+drag or right-drag moves the view, as does dragging with the move button on. On touchscreens, drag with two fingers to pan and pinch to zoom. Fill colors identify commodities, and outlines show cargo status. The label button toggles the labels above the crates and remembers your choice in this browser. Select a crate or resource below the view to highlight a box and see its bay, mission, delivery, and grid coordinates. The view previews the next actionable stop and marks it as reached when **Follow my location in game** matches it. Pickups at the same stop have a combined view, as do same-stop deliveries. Stops that mix pickups and deliveries have ordered previews so freed cells can be reused. Ship hulls are simplified from the game's own models, which belong to Cloud Imperium Games.

## Split missions into runs

When the cargo on a route doesn't fit the ship, the flight plan offers **Split into runs**. It is also in the menu beside **Add mission**. A run is one load of the ship: collect everything, deliver it, and start the next run. The preview shows what goes in each run before anything changes. A contract that is too big for one load is divided into trips of whole boxes, and **Join trips** puts it back together. If you can't fly it all yourself, you can also [share it with your community](#hauls). The game only reports progress for the whole contract, so mark the stops of each trip complete yourself; when the contract ends in game, all its trips close.

The flight plan shows one run at a time and moves on when it is finished. **Fly everything in one run** in the same menu plans all missions as a single route again.

## Earnings

**Earnings** lists the missions you complete with totals for this session, today, and everything listed. The game's log doesn't say what a contract paid, so the amount comes from the change in your aUEC balance while the game connection is on. When two contracts finish together, or your balance changes more than once around that time, the amount is left for you to enter. Buying or selling within seconds of finishing can still make it wrong, so check it then. You can correct any amount, or enter the reward when you add or edit a mission, and what you enter is kept. An hourly rate appears once a session covers enough time.

## Status board

**Status** shows how your ship and your party are doing, on the computer and on a paired phone or tablet. **Full screen** leaves only the board, for a second screen, and keeps that screen on where the browser allows it.

**Your ship** is a hologram with its shields around it, next to the numbers: each side of the shield, the hull, weapons that are ready, decoys and noise, and warnings such as an incoming missile. It also says whether you're landed and how long a quantum travel still takes. Beside it are your own health and oxygen, and food and water once they run low. All of it comes from [game telemetry](#connect-game-telemetry) on your computer and stays with you: only your own paired devices get it. The game only tells whoever flies a ship how it is doing, so gunners and passengers don't see it. At the moment, the game doesn't seem to tell how ground vehicles are doing.

If the app or your computer stops answering, a bar at the top says after 8 seconds at most from when the values are, and they turn gray. It also says when there is no connection to the community, and the party is shown as it was last.

**Tell your party** is for the members of your [party](#community). Pick the ship you're flying and press how it goes: **Ready**, **Need help**, **Under attack**, **Badly damaged** and so on. Press the same one again to take it back, which takes a second, so that pressing twice in a hurry doesn't. **Your party sees** is what it has for certain. If it couldn't be told, a red box says so, with **Try again**. The buttons are large enough for a tablet beside your keyboard. Everybody in the party sees it at once under **Party**, with a hologram of the ship and since when. Those in trouble come first, and **Need help**, **Under attack** and **Downed** are also announced in every other view of the app.

- **What is sent:** only the ship you picked and the state you pressed, to your community's server, which passes them on to your party. It doesn't store them, and forgets them when you leave the party. The app never fills them in from the game.
- **What isn't sent:** anything that the game tells about your ship or you. The shields and numbers of other members are therefore not on the board. The app is prepared to show them live, for members who agree to share theirs, but that is switched off until RSI confirms that players may share game telemetry with each other.

The party's part needs a community server with version 0.10.0 or newer.

## Community

This is the start of the app's org features, and it is optional: everything else works without it.

A community is a private, invite-only server that someone you know runs. There is no central one. There are two ways to join with an invite link:

- **In a browser:** open the link, also on a phone, and join there. The page then shows how to get the app. In the app, open **Community** at the top of the page on the computer, paste the server's address and choose **Sign in**.
- **In the app:** open **Community**, paste the invite link and choose **Sign in**. Your browser opens the community's sign-in page.

Whoever runs the community decides how you can sign in:

- **With Discord**, on Discord's own page. Neither the app nor the server sees your Discord password.
- **With a private account**, which is only a username and a password, without an email address. You type them on the community's own page in your browser and never in the app. The server keeps only a hash of the password, from which it can't be read. Use a password that you use nowhere else. If you forget it, an owner can make you a link for a new one on the community's web page.

Older servers only offer Discord.

**Members** have a rank, which decides whether they may invite people, remove members, give ranks, manage hauls, manage operations or read the activity log. Owners may do everything and set up the ranks. All of this works in the app and on the community's web page, at the server's address.

**Online**, in the app, shows which members have the app running right now. Start a **party** there and give its code to those you play with, or join theirs. Whoever leads the party can remove members or make somebody else the leader. If you'd rather not be seen, switch on **Appear offline**: then only the members of your party see that you're online. This needs a community server that has it. The section is missing on older ones. The server doesn't store who is online or in a party.

Members of a party could share their ship and location with each other in earlier versions. That is switched off for now, until RSI confirms that players may share game telemetry with each other. The app sends neither to a community, also if you had it on before, and doesn't show what somebody with an older version still shares. If it comes back, it's off until you switch it on again.

The leader can divide the party into up to 10 **squads**, choose who leads each and move members between them. Everybody else can choose their own squad. Squads need a community server with version 0.5.0 or newer.

### Hauls

A mission that is too big for one ship can be flown by several members. Choose **Post to community** on it under **Missions**, on the computer. The app suggests a part for each pickup. You can join parts, divide them by boxes or by SCU, enter amounts that the game's log doesn't tell, and tick the parts you fly yourself. Those stay in your plan and take the place of the whole mission. **Undo** brings the mission back as it was, as long as nobody else has claimed a part.

**Hauls** in the **Community** window lists what members have posted. **Claim** a free part and it is in your plan, where you can route it, load it and split it into runs like any mission. Marking its stops complete there tells the community how far you are. If you can't fly it after all, **Give back** makes it free again. Whoever posted a haul can free a part of somebody who doesn't come back, and close the haul. So can owners, and members whose rank may manage hauls. If you lose a part that way, it stays in your plan with a note until you decide whether to keep or remove it.

The game pays only the player who accepted the contract, so agree among yourselves on how to share the reward. A mission you posted counts once in your **Earnings**, for all of it, when the haul is delivered. When the game ends that contract, the app of whoever posted it closes the haul. A haul also closes once all its parts are delivered.

Stops that you mark on the community's web page, for example on your phone, are marked in your plan too, while the app's page is open and visible on the computer. They count for your route, runs, cargo bays and **Earnings** as if you had marked them in the app. If `Game.log` says that a stop is done, it stays done.

If you hold a part that isn't in your plan, such as one you claimed on the web page, the app offers it under **Missions**: **Add to plan**, or **Not now**, after which this browser doesn't ask about that part again. You can still add it under **Hauls**.

Whoever posted a haul, and everybody with a part of it or a seat in a crew, can choose **Start a party for this haul** on it, or join the one that has started, without a code. If you lead a party already, it becomes the one for the haul as well, and its members are told. The others with a part are told that there is a party and how many are in it, but not who. That's so even if you appear offline, and the app asks before you start one then. This needs a community server with version 0.9.0 or newer.

Whoever has a part can take others along. Choose how many **Seats for crew** it has, up to 7, and the haul shows **Crew wanted** in the list. Others choose **Join the crew** and what they'll do: flying, loading or escort. All members see who is in a crew. You can change your role or leave at any time. Whoever has the part can remove somebody, who then can't come back while they have it. When a part is given back or freed, its crew loses the seats.

**Add to plan** puts the part you're in the crew of in your plan too, and stops that one of you marks are marked for all of you. If the game lists the shared contract in your own `Game.log`, its cargo is still in your plan only once. Only the game pays a crew: a part you're in the crew of adds nothing to your **Earnings**, unless the game says that it paid you. If you leave or lose your seat with cargo aboard, the mission stays in your plan with a note until you decide whether to keep or remove it. If you get a seat again, or claim the part yourself, its stops are marked as they are in the community. Only what your `Game.log` said stays marked.

**Suited to you**, above the open hauls, suggests up to five free parts that fit the ship you chose: those on your route, those with one extra stop, or, if you haven't planned anything, those that start where you are. Picking something up where you are never counts as an extra stop. It says why, and whether the part goes along with the rest of your plan. Your computer works this out by itself. The community only gets asked for all its free parts, and nothing is claimed until you choose **Claim**. Crews and suggestions need a community server with version 0.11.0 or newer.

- **What is sent when you post:** the mission's title, your note, the places, cargo and boxes of each part, which parts are yours, which stops of those are done, and the game's IDs of the contract, so that apps recognize it. Afterwards, the app sends which parts you claim and which of their stops you complete, how many seats you offer, and which crews you join and what you do there. All members see it, with your name.
- **Contracts that can't be posted for now:** those that only came from [game telemetry](#connect-game-telemetry), and not from `Game.log`, until RSI confirms that players may share it with each other. That's so even if you have edited their stops. You can add such a mission yourself instead.
- **What is never sent:** what the mission pays, your balance and earnings, your ship, where you are, and the rest of your plan.
- **How long it is kept:** the server stores hauls, and deletes them 30 days after they are closed at the latest. Closed ones go earlier when there are many: it keeps the newest 50 of each member who posts, and 1,000 in all. The activity log keeps for 90 days who posted a haul, and who closed one or freed a part of somebody else, with the haul's title. If you delete your account, your parts are free again, you leave all crews, your open hauls are closed and your name is gone from all of them. The title and note you wrote stay until the haul is deleted.

This needs a community server with version 0.6.0 or newer; on older ones, nothing of it shows. Phones and tablets show your parts in the plan like any mission, but hauls are listed, posted and claimed on the computer.

### Operations

An operation is an evening that is planned ahead: a title, a time, a place if you like, and the roles that are needed. **Operations** in the **Community** window and on the community's web page lists what is coming up, with your own next one at the top. Times are in your own time zone, which is named beside them.

Open an operation and press **Sign up** at a role. If a role is full, **Join the reserve**: you move up by yourself when somebody in front of you drops out. You can also say **Maybe** or **Can't make it**, change your answer until the operation is over, and add the ship you'll bring. If the time is changed after you answered, you're asked whether you can still come. You keep your place meanwhile.

Owners, and members whose rank may manage operations, choose **New operation**. Start from a template such as **Mining** or **Combat**, check the time and the roles, and choose **Create operation**. Whoever planned an operation can change it, remove sign-ups and cancel it, and so can everybody who may manage operations. **Remove from the list** then deletes one that is cancelled or over, with its sign-ups, for everybody. What you have typed is kept if you close the window by mistake or the connection is lost, until you close the browser tab. On the web page, **Copy link** gives you a link for other members.

The app reminds you a day and half an hour before an operation that you said you're going or might go to. It also tells you once when one is new, cancelled or moved, or when you have moved up from the reserve. Its page has to be open and visible for that. What came up meanwhile is told the next time. The web page doesn't remind you.

- **What is sent:** what you write when you plan an operation, and your answer, role and ship when you sign up. All members see it, with your name. The app fills in no ship, and sends nothing from the game.
- **How long it is kept:** the server deletes an operation 90 days after its planned end, unless somebody removes it earlier. The activity log keeps for 90 days who planned, changed, cancelled or removed one and who removed a sign-up. If you delete your account, your sign-ups are removed, and the operations you planned stay without your name.

This needs a community server with version 0.12.0 or newer; on older ones, nothing of it shows.

### What a community knows

The server keeps your Discord ID and display name, or your username and a hash of your password. It also keeps your rank, the days you joined and were last seen, and what kind of device you use. Other members see your name, rank and when you joined. Owners, and members who may remove others, also see on which day you were last there, once that day is over. That's so even if you appear offline. An activity log keeps for 90 days who joined, was removed or changed something. It also keeps the [operations](#operations) that members plan, and who signs up for them. The server gets nothing from the game, unless you post, claim or join the crew of a [haul](#hauls), or send a [problem report](#report-a-problem). What you tell your party on the [status board](#status-board) is only passed on, and not stored. **Delete account** removes it all, also your name from the log, except the title and note of hauls you posted, and what you wrote about operations you planned. Copies can stay in the server's backups for about 14 days.

The app keeps your sign-in in the system keyring. If the server is down, you stay signed in and the rest of the app works as usual. A browser stays signed in for 7 days.

While the app runs, other programs and other people signed in to the same PC can reach its page, including **Community**. On a shared PC, sign out when you're done.

To run a community yourself with Docker, see [server/README.md](server/README.md).

## Report a problem

Choose **Report a problem** at the top of any screen, on the computer or a paired phone. It also works when the planner doesn't start. Where the app couldn't place a stop, has no cargo listed, or shows an error, a button beside that opens the same window with the mission and the problem filled in, so all that's left is to send it. Otherwise write what happened. You can paste or choose a screenshot, and share an idea in the same way.

The window shows the whole report before it goes anywhere, in words and word for word, and what you see is what is sent. Untick what you'd rather leave out. Nothing is ever sent by itself. There are three ways:

- **Send privately**, if you're signed in to a community whose server takes reports. It passes the report on to a private place and keeps no copy. Only the people who look after Star Map Companion for that community can read it. You don't need another account. This needs a community server with version 0.7.0 or newer, where the owner has set it up.
- **Report in public** opens a new issue on GitHub, filled in with the short facts. You need a GitHub account, and everybody on the internet can read it once you submit it there. The app shows the text and asks first. Your plan, the log lines and the screenshot aren't part of it.
- **Save as a file**, to attach to an issue or give to somebody yourself. The screenshot isn't in the file.

If a report can't be sent, for example because your community can't be reached, it stays in the window and you can try again without it arriving twice. Only if you load the page again in between can it be a second report; the window tells you. What you wrote and ticked is kept until it is sent, you start again, or you close the page. If the page is only loaded again, add the screenshot again.

- **What is in a report:** what you wrote, the app's version, your operating system and browser, and which screen was open. Unless you untick them, also your ship and plan, as far as you chose or entered them or they come from `Game.log`, the page's last errors, and, for a mission, what `Game.log` says about that one contract. A screenshot goes along only if you add one. The app makes it smaller and writes it anew, so nothing hidden in the file is left, but names and chat in the picture stay visible.
- **What the app leaves out:** names and account numbers of players in the game, your balance, earnings and rewards, your community's address and members, party codes, invite links, keys, and the user name in file paths. What you write yourself is sent as you wrote it, except that your community's address, party codes, invite and password links, and the user name in file paths are replaced.
- **Game telemetry** isn't in a report for now, until RSI confirms that it may be passed on. That means the contract you track, its objective and counts, your ship and where you are. The app can't always tell where something in your plan comes from. When in doubt it leaves it out: a stop of a contract you tracked is only in the report if `Game.log` has it too, and your ship and start only if you picked them yourself. The window says so when something is missing, so you can write it down if it matters.
- **Your name** in the community goes along only if you tick **Tell the developer who I am**. No answer comes back through the app, but then they know whom to ask.

## Game log imports

The queue follows each imported contract in `Game.log`. Pickups and deliveries are marked complete when the game records them, and **Undo stop** reverses one if needed. A contract that ends in game leaves the route: a completed contract has its stops marked done, and an abandoned or failed one is labeled so you can remove it. Removed hauls stay removed after a refresh. While the game still lists them, **Restore removed missions**, in the menu beside **Add mission**, brings them back. If `Game.log` can't be found, the queue says so.

On the game computer, choose **Try the planner with recent missions** in the menu beside **Add mission** to load up to ten of the latest contract acceptances still recorded in `Game.log`. The test queue starts recovered actions as incomplete so you can replay the route. Use **Reload last 10** to read the log again and **Back to my missions** to resume the usual plan and imports.

The companion reads active hauling contracts from local `Game.log`. It matches all three marker coordinates against bundled zone-relative reference points, including on intersystem contracts. References cover known surface sites and Lagrange stations where the coordinate frame has been confirmed against game markers. Named objective text can fill other stops across Stanton, Pyro, and Nyx. If a marker remains ambiguous or unmapped, use **Review stops** before adding the haul to a route. The reference coordinates identify known sites and do not determine the chart's schematic positions. [Hauling log format examples](https://github.com/verdantnebula/sc-tracker#how-it-works-cargo-log-parsing) · [Star Citizen Wiki position data](https://api.star-citizen.wiki/api/locations/positions)

### Change the Star Citizen installation

On the computer running the companion, open the game connection at the top right and find **Star Citizen installation**. Enter the full path to the install folder, a channel folder such as `LIVE` or `PTU`, or the `Game.log` file. Choose **Save location** to refresh imports from that path. The companion remembers your choice across restarts. Choose **Use automatic detection** to clear it and use `STAR_MAP_GAME_LOG` if set, or the default Windows or Wine install path.

## Route model

The planner supports up to 128 pending cargo actions across the selected missions. Each remaining pickup or delivery counts as one action, and several actions can share a visit. For each leg, the planner minimizes system crossings and then travel cost. It optimizes the order under pickup-before-delivery constraints, favoring lower total route points, then fewer jumps, then fewer visits. The order is exact for up to 16 actions using the planner's estimated travel costs. Larger plans use a bounded search and say **approximate order** in the flight plan. The route ends at the final destination when set, or at the last objective.

[The map catalog](data/map.json) covers selected ports, settlements, and jump points. The chart uses hand-placed 2D positions and estimated travel weights. Station separation, bearing, and relative proximity can differ from the in-game map. Route points estimate the planner's cost and do not represent distance or travel time. Cargo bay suggestions are calculated for the planned order. Route costs use map travel weights rather than fuel, deadlines, access requirements, or live quantum conditions. [RSI location guide](https://support.robertsspaceindustries.com/hc/en-us/articles/360008085873-Locations-in-Star-Citizen) · [Nyx system reference](https://robertsspaceindustries.com/galactapedia/article/0jGxP6kpG3-nyx-system)

Surface coverage includes Stanton mining and logistics outposts, Pyro cargo and delivery sites, and five documented freight locations on Nyx I. Some contract-generated destinations are still outside the catalog. Zoom in on a system chart for more outpost labels. [Stanton hauling contract locations](https://api.star-citizen.wiki/missions/2e590f88-eebb-4506-8167-f82b37e3881a?version=4.8.1-LIVE.11952564) · [Pyro trade terminals](https://sccargodeck.com/en/pyro-trade-routes) · [Nyx I freight locations](https://www.starcitizen.support/lieu/nyx-i)

The Alpha 5.0 audit compared the UEX city, station, and outpost lists across all three systems, selecting live entries with a freight elevator, cargo center, loading dock, or trade terminal. The map includes 96 of 97 matching Stanton records, all 36 in Pyro, and all 12 in Nyx. INS Jericho is the remaining Stanton record and lacks a freight elevator and cargo center. [UEX API](https://uexcorp.space/api/documentation/) · [INS Jericho facilities](https://www.citadelsc.com/en/map/ins-jericho)

The versioned Star Citizen Wiki data supplies some mission location pools and positions. Its 4.10.3 snapshot predates the installed 5.0 build. The game's English localization file confirms names and aliases. The accepted contract and its markers are the source for destinations allocated at runtime, including procedural settlements on Nyx I. [Wiki game data versions](https://api.star-citizen.wiki/api/game-versions) · [Alpha 5.0 patch notes](https://robertsspaceindustries.com/en/comm-link/Patch-Notes/21486-Star-Citizen-Alpha-50)

The plan is saved on the computer running the companion, beside its settings, and each browser keeps a copy.

## Build from source

Install Rust 1.92 or newer. Linux desktop launches use D-Bus and a default browser registered with `xdg-open`.

```sh
cargo run --locked
cargo test --locked
node --test tests/*.test.mjs
```
