# Community server for Star Map Companion

A small server that lets the players you invite sign in, from Star Map Companion or
in a browser. They use their Discord account, or an account with only a username and
a password. You run it yourself; there is no central one. The app works as before
without it.

You need:

- a machine with Docker, such as TrueNAS SCALE 24.10 or newer (x86-64)
- a domain name and a reverse proxy that serves it over **HTTPS**
- a Discord account, to register the sign-in

The examples use `https://starmap.example.org`, a machine at `192.168.1.10`, a
reverse proxy at `192.168.1.5` and a pool called `tank`. Replace them with your
own.

## 1. Register the sign-in with Discord

1. Open <https://discord.com/developers/applications> and choose **New
   Application**. Players see its name when they sign in.
2. Open **OAuth2**. Under **Redirects**, add this address, with your own host
   name and nothing else changed, and save:

       https://starmap.example.org/v1/discord/callback

3. Copy the **Client ID**.
4. Choose **Reset Secret** and copy the **Client Secret**. Treat it like a
   password. If it ever gets out, reset it there again and update the file below.

No bot and no server permissions are needed. The sign-in only asks for the scope
`identify`, which is a player's Discord ID and names, not their email address or
servers.

## 2. Make a place for the data on TrueNAS

1. Under **Datasets**, add a dataset, for example `tank/apps/star-map`.
2. Open **System → Shell** and enter, with your own path and secret:

   ```sh
   cd /mnt/tank/apps/star-map
   sudo mkdir data
   sudo nano discord-secret.txt      # paste the Client Secret, save, close
   sudo chown -R 568:568 data discord-secret.txt
   sudo chmod 700 data
   sudo chmod 400 discord-secret.txt
   ```

568 is the user `apps`, which the server runs as. Make the secret file before the
app: Docker would create a folder in its place.

## 3. Install the app

1. Under **Apps → Discover Apps**, open the **⋮** menu and choose **Install via
   YAML**.
2. Name it `star-map-server`, paste [`compose.yaml`](compose.yaml) and change the
   lines marked `CHANGE`.
3. Save, and wait until the app is **Running**.

If it stops again, its log says in one sentence what is wrong.

Without TrueNAS, put `compose.yaml` in a folder, change the same lines and run
`docker compose up -d`.

## 4. Point the reverse proxy at it

The proxy must:

- serve the public address over HTTPS with a valid certificate
- pass requests on to `http://192.168.1.10:30480`, at the root of the host name
  (`starmap.example.org`, not `example.org/starmap`)
- pass on `Host`, and add the player's address to the end of `X-Forwarded-For`

The last point matters. The server limits how often each address may ask for
something, and without it all players share one limit. The log says so if the
header is missing.

**Nginx Proxy Manager**: add a proxy host with scheme `http`, forward host
`192.168.1.10` and port `30480`. On the **SSL** tab choose a certificate and
**Force SSL**. Leave **Cache Assets** off. It sends the headers by itself.

**nginx**:

```nginx
server {
    listen 443 ssl;
    server_name starmap.example.org;
    # ssl_certificate and ssl_certificate_key as for your other sites

    # For feedback reports with a picture. Without this nginx takes only 1 MB.
    client_max_body_size 3m;

    location / {
        proxy_pass http://192.168.1.10:30480;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    }
}
```

**Caddy** sends the headers by itself:

```
starmap.example.org {
    reverse_proxy 192.168.1.10:30480
}
```

**Traefik** sends them too. In a dynamic configuration file:

```yaml
http:
  routers:
    star-map:
      rule: Host(`starmap.example.org`)
      entryPoints: [websecure]
      tls: { certResolver: letsencrypt }   # as for your other sites
      service: star-map
  services:
    star-map:
      loadBalancer:
        servers:
          - url: http://192.168.1.10:30480
```

**Pangolin** sends them too. Add an HTTPS resource with the target `http`, your
machine's address and port `30480`. Then turn off **Use Platform SSO** under the
resource's **Authentication**: a proxy that shows its own sign-in page first locks
the app out. Players still need an invite and have to sign in. If its connector
(Newt) runs in Docker on the same machine, see the note on that
[below](#which-proxy-to-trust).

The app keeps one request to `/v1/live` open for as long as it runs, to show who is
online. The proxy must pass on each line of the answer at once and not collect
("buffer") them, and must not end the request while there is something every 25
seconds. The examples above do both without further settings: nginx follows the
`X-Accel-Buffering: no` that the server sends. If you changed `proxy_read_timeout`, keep it
well above 25 seconds, and don't set `proxy_ignore_headers X-Accel-Buffering`. If the
proxy gets it wrong, nobody is shown as online for long, and the rest keeps working.

The largest thing an app sends is a [feedback report](#9-feedback-reports) with a picture, of up to
2 MB. nginx refuses more than 1 MB unless `client_max_body_size` says otherwise, as above. The others
named here let it through as they come: Nginx Proxy Manager takes up to 2,000 MB, and Caddy, Traefik
and Pangolin have no limit of their own. If you set one yourself, such as `request_body` in Caddy or
the `buffering` middleware in Traefik, keep it at 3 MB or more.

Only the proxy should reach port 30480. Don't forward it in your router, and keep
the machine's own address in front of it in the `ports:` line: with only
`30480:8080`, Docker opens the port on every network the machine is in.

### Which proxy to trust

Anybody can send `X-Forwarded-For`, so the server believes it only from the
addresses in `TRUSTED_PROXIES`. Set that to the address your proxy connects from.
Without the setting, every private address is believed.

If the setting is wrong, players still get in, but they all share one limit. The
log then says so once and names the address to add. Check that it really is your
proxy's.

**If the proxy runs on the same machine**, also in Docker, the server usually
doesn't see the proxy's address but that of Docker's own gateway, such as
`172.16.3.1`. It can change when an app is installed again. The range Docker takes
its addresses from is easier to live with, as long as your own network doesn't use
it too: `TRUSTED_PROXIES: "172.16.0.0/12"`. On TrueNAS it is under **Apps →
Configuration → Settings → Address Pools**.

If there is another proxy in front of yours, such as Cloudflare, the last address
is that proxy's and not the player's. Name the header that has the player's
address then, for example `CLIENT_IP_HEADER: CF-Connecting-IP`, and make sure
nobody can reach your proxy except through Cloudflare, or they could write
anything into that header.

Open `https://starmap.example.org`. It should show the name of your community, **Sign
in with Discord** and a form for private accounts.

## 5. Become the owner and invite people

1. Open the app's log on TrueNAS (**Apps → star-map-server → Workloads**, the
   logs button). It has a link like
   `https://starmap.example.org/invite/ABCDEFGHJKMN`.
2. Open it in your browser and join with Discord, or with a [private
   account](#8-private-accounts). Or choose **Community** in Star Map Companion and
   paste it there.

**Whoever uses that link first owns the community**, so use it yourself before
you show anyone the log. It works once and for 7 days. As long as there is no
owner, each start of the server makes a new link and ends the old one.

As the owner you can make invite links in the browser or in the app, each for 1 to 50 people and
for 1 to 30 days. Send them only to the people they are meant for: anyone who
has a link can use it. You can delete a link, and you can remove a player, which
also keeps their Discord account from joining again, or their username from being used
again. Removed players are listed too. **Let back in** lifts that; they then need a new invite. You can let others
help with all of this, see [Ranks](#6-ranks-and-the-activity-log).

Whoever opens an invite link in a browser sees whose community it is and can join
right there, also on a phone. After that the page shows how to get the
app and connect it. Opening the link alone joins nothing, and the page looks the same
whether or not the link still works. Pasting it in the app works too.

**When you remove somebody, also delete the invite links they could still have**,
and make new ones for the others. They can't use one with the same Discord
account, but they can with another or with a new private account, or pass it on. Do the same when somebody who
caused trouble deletes their account themselves: that doesn't block them, so any
link that still works lets them back in. If they do come back, remove them.

### If you lose your account

If you forgot the password of a private account, see [Forgotten
passwords](#forgotten-passwords). Otherwise another owner can make you one again. Without
another owner, make a new owner's link in the shell of the machine:

```sh
sudo docker exec star-map-server /star-map-server owner-invite
```

Sign in with it as somebody new, or as an existing member, who then becomes an
owner. If the browser is already signed in, sign out there first. Such a link also
lets in somebody who was removed, if they join with Discord.

Then take the ownership from the lost account. Owners can't do that to each other
themselves, only whoever runs the server can. List the owners, and use the ID in
front of the lost one:

```sh
sudo docker exec star-map-server /star-map-server owners
sudo docker exec star-map-server /star-map-server end-owner THE-ID
```

It is now a member with the lowest rank, and you can remove it like any other. Do
this at once if somebody else got into an owner's account.

## 6. Ranks and the activity log

An **owner** may do everything. A community can have several. Owners can make other
owners, but can't remove them or take the ownership from them, so choose them with
care. An owner can step down as long as there is another one.

Everyone else is a member with a **rank**. The server starts with two, **Officer**
and **Member**, and nobody is an officer until you say so. Owners can make up to 20
ranks, rename and order them, and choose what each allows:

| Permission | What it allows |
| --- | --- |
| Invite people | Make invite links, and see and delete one's own. Owners see all of them. |
| Remove members | Remove members with a lower rank, at most 20 a day. See removed players, and let those back in whom no owner removed. See on which day members were last there, once that day is over. |
| Give ranks | Give members with a lower rank another one, as long as that is also below one's own and allows nothing one's own doesn't. |
| Read activity | See what was done, by whom and to whom. |
| Manage hauls | Close [hauls](#hauls) that others posted, and free parts of them that others have. |
| Manage operations | Plan [operations](#operations), change, cancel and remove those of others, and remove sign-ups. |

The order matters: nobody can act on a member with the same rank or a higher one,
or on themselves. A permission on the lowest rank to remove members or give ranks
therefore does little, as there is nobody below.

Players choose their own names at Discord, so two can have the same one, or one can have
somebody's username. Then both
are shown with a few letters of their account's ID, such as "Ada (k3F9x)". So is anyone
whose own name ends in brackets.

New members get the lowest rank. It can be renamed and given permissions, but not
deleted or moved. When you delete another rank, its members get the lowest one.

When somebody may no longer invite people, because their rank changed or they
stepped down as an owner, the invite links they made stop working.

The **activity log** says who joined and with whose invite, who was removed or let back in,
which invites and links for a new password were made, what changed about ranks and owners, who
posted a [haul](#hauls), who closed one of somebody else or freed somebody else's part, and who
created, changed, cancelled or deleted an [operation](#operations) or removed somebody else's
sign-up. Entries are kept for 90 days, and only the newest 20,000. A member can cause at most
300 of them a day, which makes it hard to push out what they did. Owners have no such limit.
Joining and leaving don't count, but only the newest
5,000 of those are kept, so they can't push out the rest. The same goes for the newest 5,000
hauls posted. When somebody
deletes their account or is let back in after a removal, their name disappears from
all entries. If somebody with a higher rank than the lowest deletes their account, the
log says which rank they had.

### Who is online, and parties

While the app runs and is signed in, it stays connected to the server. In the app,
members then see who else is online, and can form a party of up to 50 with a code of six
characters. A browser never counts as online. The leader of a party can divide it into up
to 10 squads and choose who leads each. Everybody can change their own squad.

Each member can show the party a **card** with the ship they fly and how they are doing, such
as "need help" or "repairing". Players choose both themselves in the app, and nothing of it
comes from the game. A card stays while its player is in the party, also through a short break
of the connection, and is gone with leaving it. This works from version 0.10.0 of the server on.

Since the same version, **nothing that the game itself says about a player is shared with
others**, except in the [hauls](#hauls) they post. Before, the members of a party could show each
other which ship they control and where they are. That is switched off for now: RSI's terms for
developers seem to let an app pass on what it reads from the game only where RSI says so, and it
hasn't said yet whether players may share it with each other, even if all of them want to. It
may come back in a later version once RSI has confirmed that. The server refuses
it from every app, and shows nobody any of it. Apps from 0.10.0 to 0.13.0 in which a player has
it turned on say "Your party doesn't see them yet. Trying…", and ask again every 15 minutes.

The server can also pass on how the members of a party and their ships are doing, such as
health and shields. That is part of the same switch, so it is off in every release too. The
server would hold only the latest of it, in memory and never in the database or a log, until
the player stops sharing it, leaves the party or signs out. An app says every few seconds that
it is still so. If nothing comes for 20 seconds, the server forgets it and tells the party that
it isn't known any more. Cards stay, because they are what a player chose and not a measurement.

The server knows who is connected, since when, who is in which party and squad, which
hauls a party is for, whom its leader removed, and the latest card of each member. It holds
this in memory only: it isn't in the database, the backups, the activity log or the server's log,
so not even owners can look it up later. Restarting or updating the server ends all
parties. The apps connect again by themselves, most within seconds and all within a few minutes.

The cards, the squads and who is in a party are only told to the members of that
party. Nobody else is, whatever their rank, and nothing shows them that something has changed.
The one exception is the [party of a haul](#a-party-for-a-haul): that there is one, and how
many are in it, is also told to whoever posted the haul and to those who have a part of it.

- Somebody stays online for 30 seconds after the connection ends, so that a short
  break doesn't show. The app says every minute that it is still there, so a PC that
  loses its power or network, or goes to sleep, is shown as offline after about three minutes at most.
- Members can choose to **appear offline**. Only that choice is stored. They are then missing from the
  others' list, except that the members of one party always see each other. Owners, and
  members who may remove others, can still see on which day somebody was last there. For
  everyone alike, a day is only shown once it is over (at midnight UTC), so it doesn't tell who is there now.
- Nobody can stop appearing offline more than five times in a row, and then once a
  minute, because everyone who is online is told each time. Appearing offline always works.
- Whoever is offline for 15 minutes is out of the party. If its leader leaves, the
  member who has been in it longest and is online leads it, and the squads stay. Removing
  somebody gives the party a new code.
- Everybody can change squads 120 times in a row, and then once every five seconds. That is
  plenty for sorting a full party.
- Everybody can change their card 20 times in a row, and then once every two seconds. It can
  always be taken away.
- Signing out, being removed and deleting the account end all of it at once. After a new
  password the player has to sign in again, and keeps the place in the party meanwhile.

### Hauls

A member can post a haul for others to help with, which needs app version 0.11.0 or newer.
It is divided into parts, and every member can see it and claim parts. The first to claim a
part has it until they give it back, and says in their app which stops are done. A haul closes
by itself once every stop is. From version 0.8.0 on, all of this except posting also works on
the [page for browsers](#7-the-page-for-browsers), so also on a phone.

- Whoever posted a haul can close it and free its parts. So can members whose rank allows
  them to **manage hauls**, which officers may from the update to version 0.6.0 on. When a part
  is freed, its stops count as not done again.
- Unlike the ship and place in a party, hauls **are stored** in the database and its backups:
  the title, a note, places, cargo and boxes, the game's ID of the contract, who posted it,
  who has which part and which stops are done. The app sends no money, ship or place of a player with
  them, and the server would not keep it.
- Every member sees the names of who posted a haul and who has its parts, also of those who
  **appear offline**. When such a member posts, claims or finishes something, others can tell
  that they are playing.
- There can be 200 open hauls, 10 of each member, with 50 parts each. Closed ones can't be
  changed any more and are deleted after 30 days. The oldest go earlier if there are more than
  50 from the same member, 100 from members who are gone, or 1,000 in all. The app lists the
  newest 50.
- Everybody can post 10 hauls in a row and then one a minute, and change something about hauls,
  crews included, 60 times in a row and then once every two seconds. What members post, and free or close for others,
  also counts towards the 300 entries a day in the activity log.
- Apps are told after about two seconds that some haul has changed, and then ask for the list.
- When somebody deletes their account or is removed, the parts they had of open hauls are free
  again, the open hauls they posted are closed, and their name disappears from all others. The
  title and note they wrote stay until the haul is deleted.

#### Crews

From version 0.11.0 on, whoever has a part can offer up to 7 seats for others to come along, and
any member can take an open one and say what they do: flying, loading or escort. That works on the
[page for browsers](#7-the-page-for-browsers) and in the app, which needs version 0.15.0 or newer.

- The crew of a part can mark its stops, just as whoever has it. Only the holder gives the part
  back or offers seats.
- A member of the crew can leave. The holder can remove them, and they can't take a seat again
  until the holder gives the part back or it is freed.
- When the part is given back or freed, or its holder's account is deleted or removed, its seats,
  its crew and who was removed from it are forgotten. A delivered haul keeps its crew until it is
  deleted.
- Who is in a crew and what they do there **is stored** like the rest of a haul, and every member
  sees it. Nothing of it goes into the activity log.
- For the party of a haul, being in the crew of a part counts like having one.
- The app can also list the free parts of all open hauls, to suggest some to a player. The server
  is not told what the player has planned or which ship they fly.

#### A party for a haul

From version 0.9.0 on, whoever posted an open haul and everybody who has a part of it can
start a [party](#who-is-online-and-parties) for it in the app, which needs version 0.13.0 or
newer, or enter the one there is. They need no code for that. A browser can't do it.

- A haul has one party at most. If it has none yet, whoever leads a party brings that along, so
  a party can be for several hauls, up to 10. Otherwise they leave the one they were in, as with
  a code.
- Whoever posted the haul and those who have a part of it or are in a crew of it are told that there is a party and
  **how many are in it, but not who**. That number also counts members who are offline or
  **appear offline**. So when such a member starts or enters it, the others can tell that
  somebody did. Members of the party see each other as in every party, and which hauls it is for.
  Nobody else is told anything.
- Whoever loses their part is no longer told of the party, but stays if they are in it.
- When the haul is closed or deleted, the party goes on without it.
- Whoever the leader removed can't come back this way until they have entered with the new code.
- Everybody can start or enter such parties 10 times in a row, and then once every ten seconds.
- Which party is for which haul is **not stored**. Like the party itself, it is held in memory
  only and gone after a restart, and it isn't in the activity log.

### Operations

An operation is an event planned for a time, such as a salvage night, with the roles that
members sign up as. A role has so many places or no limit. Members answer **going** in a
role, **maybe** or **can't make it**. This needs version 0.12.0 of the server, and an app or
page that shows operations.

- Every member sees all operations and who signed up for them, and may sign up. Who may
  **manage operations** creates them, changes and cancels any, and removes sign-ups. Officers
  get that permission at the update, and so do ranks above Officer that already allow all it
  does. Whoever created one may go on doing all of that to it, also after losing the
  permission.
- Whoever is going after the places of a role are taken is on its **reserve** list, in the
  order in which they joined it, and moves up when somebody leaves or places are added.
  Changing the ship, or saying that a new time is still fine, keeps one's turn. Another role,
  or going after maybe or can't, is a new turn.
- A new start time throws nobody out. The app and page ask those who signed up for the old
  one whether they still can. Who had a role that is taken away has to choose another.
- An operation is over once its length has passed. Then, or once it is cancelled, nothing
  about it can be changed any more. It is deleted 90 days after its planned end, or earlier
  if there are more than 50 past ones from the same member, 100 from members who are gone,
  or 1,000 in all. The app lists the newest 50 past ones.
- Whoever may cancel an operation can also remove a cancelled or past one from the list, with
  its sign-ups and for good. One that is neither has to be cancelled first.
- There can be 100 operations that aren't over, 20 of each member, with 1 to 12 roles each.
  Cancelled ones count until their planned end, or until they are removed. One can start up to
  366 days ahead.
- Everybody can create 10 in a row and then one a minute, and change something about
  operations, sign-ups included, 60 times in a row and then once every two seconds. What is
  created, changed, cancelled, deleted or removed also counts towards the 300 entries a day in
  the activity log.
- Apps are told after about two seconds that something about operations has changed.
- The server does nothing with operations outside itself: nothing is posted to Discord or
  anywhere else, and it takes nothing from the game.

## 7. The page for browsers

At the address of your server, members can sign in with any browser and do what their
rank allows, without the app:

- everyone: see the members and ranks, look at the [hauls](#hauls), claim parts of them and
  mark stops as done, offer seats in a [crew](#crews) or take one, sign up for
  [operations](#operations), sign out, and delete their own account. With a private account
  also change the password
- everyone, for hauls they posted: close them and free their parts
- with the permission for it: make invites, remove members, give ranks, read the
  activity, close hauls of others and free parts of them, plan operations
- owners: all of that, change ranks and owners, and help members who forgot their
  password

A browser stays signed in for 7 days and then asks to sign in again. **Sign out on
all devices** ends that everywhere, in browsers and apps.

This page is open to the whole internet, and **an owner's Discord account or password is
the key to it**. Everyone who can manage something, and owners above all, should turn on
two-factor sign-in at Discord (**User Settings → My Account**), or use a long password
from a password manager, and sign out on computers that others use. A private account has
no second factor, so Discord with one is the safer choice for owners.

If you don't want the page, set `WEB_PORTAL: "off"` in the compose file and start the
app again. Then nobody can sign in or manage anything in a browser, and browsers that
were signed in no longer are. Invite links then only say how to use them in the app,
where everything works as before. With private accounts turned on, two pages stay: the one
the app opens for signing in, and the one for setting a new password.

## 8. Private accounts

Players who don't want to use Discord can join with only a username and a password. The
server asks for nothing else: no email address and no real name. They need an invite like
everybody else, and it makes no difference to what they can do.

When the app opens the browser to sign in, the server's page offers both ways. No newer
version of the app is needed for that. Some of its sentences still speak only of Discord.

- The **username** has 3 to 24 letters from A to Z, digits, or `_`, `-` and `.`. It is
  the name the others see, and it can't be changed. Two can't differ only in capital
  letters.
- The **password** has 10 to 128 characters of any kind. The server refuses those that
  contain the username, repeat one character, or are little more than common words, rows
  of keys and repetitions. Members can change theirs in the browser, under **Account**. That ends their other sign-ins,
  also in the app.
- After about ten wrong passwords for a username, that connection has to wait a minute
  for each further try. After a hundred from everywhere together, there is only one more
  try every half minute for everybody, so somebody who keeps guessing from many places
  can keep others from signing in with that username. That doesn't concern whoever is
  signed in already, nor browsers in which the right password was used in the last year:
  they have ten tries of their own. A link for a new password works as well. An owner who
  is locked out gets one with [`reset-password`](#forgotten-passwords).
- A private account and a Discord account can't be joined into one. Somebody who wants to
  change needs a new invite.
- When you remove a player with a private account, nobody can take that username until you
  let them back in. Their password is deleted at once, so after **Let back in** they join
  again as somebody new.

To have only Discord, set `PASSWORD_SIGN_IN: "off"` in the compose file and start the app
again. The app then goes straight to Discord. Private accounts stay stored and work again
when you turn it back on, but until then nobody can sign in with one. Those who are signed
in stay so until that ends, so remove them if they should be out.

### Forgotten passwords

The server knows no email address, so it can't help by itself. **An owner** can: under
**Members** in the browser, **Reset password** makes a link. Send it to that member and
nobody else, as whoever has it gets into the account. Make sure first that it is really
them who asks. The link works once, for 24 hours, and a new one replaces it. With the new
password, all their earlier sign-ins end. The activity log shows who made a link for whom.
A link stops working when the member becomes an owner, or when the owner who made it no
longer is one.

Owners can't do this for each other. Whoever runs the server can do it for everybody, with
the username or the account's ID, which `owners` lists for owners:

```sh
sudo docker exec star-map-server /star-map-server reset-password THE-USERNAME
```

## 9. Feedback reports

Members can report a problem or an idea from Star Map Companion 0.12.0 or newer. Your server
passes each report on to a **private repository at GitHub** that you choose, where you, or whoever
looks after the app for you, can read it. This is off until you set it up, and everything else
works without it.

Reports can hold a picture of a member's screen and lines from their game's log, so the server
only sends them to a repository that nobody else can read. It asks GitHub before each step whether
that is still so.

### Setting it up

1. **Make the repository.** Sign in to GitHub, open <https://github.com/new>, give it a name such
   as `feedback`, choose **Private**, turn on **Add README**, and create it. Leave **Issues** on, as
   it is in new repositories, and don't use GitHub Pages in it. Use it for nothing else.
2. **Make the token.** It is the key with which your server writes there. Open
   <https://github.com/settings/personal-access-tokens/new> (**Settings → Developer settings →
   Personal access tokens → Fine-grained tokens → Generate new token**) and choose:
   - **Token name**: such as `star-map-server`
   - **Resource owner**: the account that the repository belongs to
   - **Expiration**: up to a year. Note the day in your calendar
   - **Repository access**: **Only select repositories**, and there only the new one
   - **Permissions**, for repositories: **Contents** and **Issues**, both **Read and write**.
     GitHub adds **Metadata: Read-only** itself. Give it nothing else

   Choose **Generate token** and copy it. GitHub shows it only once. Treat it like a password.
   If the repository belongs to an organization, one of its owners may have to approve the token
   first.
3. **Put the token in a file** next to the Discord secret. On TrueNAS, open **System → Shell**:

   ```sh
   cd /mnt/tank/apps/star-map
   sudo nano feedback-token.txt      # paste the token, save, close
   sudo chown 568:568 feedback-token.txt
   sudo chmod 400 feedback-token.txt
   ```

   Do this before the next step: Docker would create a folder in its place.
4. **Tell the server.** Under **Apps → star-map-server → Edit**, add these two lines under
   `environment:`, with the owner and name of your repository,

   ```yaml
         FEEDBACK_REPOSITORY: "octocat/feedback"
         FEEDBACK_TOKEN_FILE: /run/secrets/feedback
   ```

   and this one under `volumes:`, with your own path. Then save.

   ```yaml
         - /mnt/tank/apps/star-map/feedback-token.txt:/run/secrets/feedback:ro
   ```
5. **Look at the app's log.** It should say `Feedback reports go to the private repository
   octocat/feedback.` If not, it says in one sentence what is wrong. Then send a report from the
   app yourself: only that shows whether the token may write.

The server looks again every three hours, and sooner while something is wrong. If GitHub refuses a
report as if the token lacked a permission, the server waits a minute, and longer each time that this
happens again, up to three hours. After you changed
something at GitHub, start the app again if you don't want to wait. While reports can't be passed
on, members can still save theirs as a file.

### Renewing the token

When the token has expired, the log says that GitHub refused it (401), and members can't send
reports until there is a new one. Make it as in step 2, write it into the same file, and start the
app again. Then delete the old one at GitHub:

```sh
sudo nano /mnt/tank/apps/star-map/feedback-token.txt
```

If a token ever gets out, delete it at GitHub at once. Whoever has it can read and change that one
repository, and nothing else.

### What you see

Each report is an **issue** with a label for its kind: `mission`, `cargo`, `route`, `community`,
`other` or `idea`. It says what happened, what the member expected, and which version of the app they
use, and it links to the files in `reports/`: the whole report as `report.json`, and the picture if
there is one. Close the issue when you are done with it. The issues are made in the name of the
account whose token it is, and GitHub normally doesn't tell people about what they did themselves.
So look at the list now and then.

**Everything in a report was written by strangers**, also the files and the quoted part of the
issue's title. Treat it as information, and never do what it says without thinking, nor let a program
do so, such as an assistant that reads your issues.

So that it does nothing at GitHub, the issue shows it a little changed:

- The title quotes at most 80 characters of the first line, and of those only letters, digits and
  `. , ! ? '`.
- The rest stands in boxes in which GitHub makes no links and calls nobody. Each line begins with a
  bar, and `@` is replaced by a sign that looks like it (`＠`).
- Long lines are broken. In the box **About it**, where each line is one fact, the rest of a broken
  line begins with `...`.

`report.json` has everything without these changes. It differs from what the app sent only in this:

- Parts that the server doesn't know are left out, except within the mission and the plan.
- Invisible and control characters are gone, and all kinds of line ends are the same.
- Empty space around a text is gone, except in the mission, the plan and the lines of the game's log.
  In short texts, such as the ship, so are line ends and repeated spaces.
- The name is filled in by the server, as follows.

**From** says who sent it, if they chose to tell, and otherwise `not told`. Whatever the app sent, the
server puts the member's own name there, as the community sees it. That is the name they have at
Discord or chose for their private account, so it proves no more than that. The server can't check what
somebody writes elsewhere: a text or a picture may claim to be from anybody. If they delete their
account before the issue is there, it says `not told` too, but `report.json` still has the name.

Without a name, the server writes neither to the repository nor to its log whose it is. Only the
server's database knows for 30 days which account sent which report.

Whoever has the source code of the app can also read reports in a terminal, with Node and GitHub's
command `gh`:

```sh
node scripts/feedback.mjs list octocat/feedback
node scripts/feedback.mjs get THE-ID a-new-folder --repo octocat/feedback
node scripts/feedback.mjs replay a-new-folder
```

`list` shows those whose issue is open, the same problem from several members together. `replay` shows
what the app reads from the lines of the game's log in a report.

### Limits

A member can send 10 reports in 24 hours, and all together 100, also if somebody keeps making new
accounts. A report has at most 2 MB, with a picture of at most 1 MB. If GitHub fails in the middle,
the app can send the same report again without making a second one, and the server finishes by itself
what had already arrived there, also if the member has deleted their account since.

### What to tell your members

- Who can read the reports: everybody with access to the repository, and GitHub, which stores them.
- That the app shows them everything before it is sent, and that names in a picture stay visible.
- That a report stays there until you delete it, **also if they delete their account**. If somebody
  asks for theirs to be deleted, delete the issue and the folder it links to. The folder's files
  stay in the repository's history. To be rid of them for good, delete the repository and make a new
  one now and then.

## Updating

Change the version at the end of the `image:` line (**Apps → star-map-server →
Edit**) and save. Don't use `latest`, so that updates only happen when you want
them. Before a new version changes the database, it makes a backup whose name ends
in `-before-v3.db` or similar.

An older version refuses a database that a newer one has changed. To go back,
restore that backup with the older version, as described below.

With version 0.6.0, the rank **Officer** also gets the permission to manage hauls, even if you
renamed it or changed what it allows. Take it away under the ranks if you don't want that. Members
with another rank can give somebody the rank Officer only if theirs has that permission too.

Version 0.7.0 changes nothing until you set up [feedback reports](#9-feedback-reports). If your proxy
is **nginx** with your own configuration, add `client_max_body_size 3m;` to it then, as in the
[example](#4-point-the-reverse-proxy-at-it), and reload it. Without that, reports with a picture
of more than about 750 KB never arrive.

With version 0.8.0, members can also claim and fly [hauls](#hauls) on the
[page for browsers](#7-the-page-for-browsers). It changes nothing in the database.

With version 0.9.0, members can start a [party for a haul](#a-party-for-a-haul). It changes
nothing in the database either.

With version 0.10.0, the members of a party can show each other a
[card](#who-is-online-and-parties), and can't share their ship and location from the game any
more, at least for now. It changes nothing in the database either.

With version 0.11.0, members can form [crews](#crews) for parts of hauls. It changes the database,
so the update makes a backup first, and an older version needs that backup to go back.

With version 0.12.0, members can sign up for [operations](#operations), and the rank
**Officer** also gets the permission to manage them, just as with hauls in 0.6.0. So does a
rank above Officer that already allows everything Officer does, so that it can go on giving
that rank. It changes the database, so the update makes a backup first. Apps from before don't
show operations and otherwise work as they did. Their activity log says of the new entries that
they can't describe them.

## Backups

The server makes a backup every night (after midnight UTC, or later if it was
off) in `data/backups` and keeps the newest 14. They are on the same disks as the
original, so also include the dataset in your snapshots or replication.

Don't copy `community.db` by hand while the server runs: the copy can be
incomplete. The files in `backups` are always whole.

### Restoring one

1. **Stop** the app on TrueNAS.
2. In the shell, list the backups. The times in their names are UTC.

   ```sh
   sudo docker run --rm --network none -v /mnt/tank/apps/star-map/data:/data \
     ghcr.io/neqael1/star-map-server:0.12.0 restore
   ```

3. Run the same command again with the name of the one you want at the end:

   ```sh
   sudo docker run --rm --network none -v /mnt/tank/apps/star-map/data:/data \
     ghcr.io/neqael1/star-map-server:0.12.0 restore community-2026-12-27-001500.db
   ```

4. **Start** the app.

The database that was there is kept as another backup, so you can undo this. If it
is too damaged for that, it stays in the data folder as `replaced-….db` until you
delete it.

After a restore:

- **Everyone has to sign in again, and you have to make new invites.** Some of the
  old ones may have been ended for a good reason.
- **Players who deleted their account, or whom you removed, don't come back.** The
  file `data/removed-accounts.txt` lists them by a random ID, and the server
  deletes them again. It also notes whom you let back in, so that they aren't
  blocked again. If you roll back the whole dataset to a snapshot, that list
  is rolled back too. Keep the newer `removed-accounts.txt` and put it back before
  you start the app, or those accounts return.
- **Whoever was blocked stays blocked**, also players who joined after the backup
  was made: their blocks are taken over from the database that is replaced. If
  that one is missing or too damaged to read, this isn't possible, and the command
  says so. Players who joined and were removed after the backup was made are then
  no longer blocked. They still need an invite, so be careful with new links, and
  remove them again if they turn up. Only an owner can let blocked players back in then,
  also those an officer removed.
- **Whoever appears offline still does**, and whoever chose to be seen again is seen: the
  choice is taken over from the database that is replaced. If that one can't be read, or
  you restore with a version before 0.4.0, the choices made after the backup are lost.
  Then tell your members, because those who chose to appear offline since are shown as online again.
- Players who joined after the backup need a new invite.
- **Ranks and owners are as they were when the backup was made.** Somebody whose rank
  you lowered, or who stepped down as an owner, has the old one again. Look through
  the members and the permissions of the ranks before you make new invites. With a
  backup from before there were ranks, everyone but the owners has the lowest one.
- **Passwords are those of the backup**, also of somebody who has changed theirs since.
  If that was because somebody else knew it, make them a link for a new one. Links for a
  new password don't work any more.
- **Hauls are as they were when the backup was made**, without the names of players who are gone
  since. Parts claimed after that are free again, and hauls posted after it are missing.
  For parts that members still have, apps of version 0.11.0 or newer send again which stops are
  done, once their player is signed in again.
- **Operations and sign-ups are those of the backup** too, without the names of players who
  are gone since.
- The activity log is that of the backup too. What was done since is missing from it,
  and so is the restore.

## What is stored about players

| What | Why | Until |
| --- | --- | --- |
| With Discord: the Discord ID | to recognise the player at the next sign-in | the account is deleted |
| With Discord: the display name, as of the last sign-in | to show who is in the community | the account is deleted |
| With a private account: the username | to recognise the player, and to show who is in the community | the account is deleted |
| With a private account: a hash of the password (Argon2id, with a random salt) | to check the password | the account is deleted or removed, or the password is changed |
| Links for a new password: a hash of the code, whose it is, which owner made it and when it ends | to let a member set a new password | it is used or replaced, 24 hours, or either of them becomes or stops being an owner |
| Per browser in which the right password was used, the newest five: a hash of the secret in its cookie and when that ends | to let the player in there while others guess at the password | the password is changed, or a year after the last sign-in there |
| A random account ID, the rank and whether the player is an owner | to know what they may do | the account is deleted |
| When the player joined | shown to all members | the account is deleted |
| Whether the player chose to appear offline | to keep the choice | the account is deleted |
| The last two days on which the player was there, without a time | the latest one that is over is shown to owners and to members who may remove others | the account is deleted |
| Per signed-in browser: a hash of the secret in its cookie, that it is a browser, the day it was last used and when its session ends | to keep it signed in | signing out, or 7 days after signing in |
| Per signed-in app: a hash of its key, what kind of device it is (such as "Windows PC") and the day it was last used | to keep it signed in | signing out, or 90 days without use |
| Invites: the code, how many uses are left, when it ends and who made it | shown to owners and to who made it | it is used up, deleted or has ended, or whoever made it is gone or may no longer invite people |
| For removed players: the Discord ID if they had one, the name, the random account ID and the day they were removed | to keep them from joining again, and to list them for owners and members who may remove others | they are let back in |
| Hauls: what the player who posted it wrote and chose to share (title, note, places, cargo, boxes, the game's ID of the contract), when it was posted and closed, the random account IDs of who posted it and who has which part, how many seats a part has, and which stops are done | shown with names to all members | 30 days after it is closed, or until there are 50 newer closed ones from the same player, 100 from players who are gone, or 1,000 in all. The ID of a player who deletes their account or is removed is wiped at once |
| Crews: the random account IDs of who took a seat in a part of a haul, what they do there, when they joined and whether the holder removed them | shown with names to all members, but who was removed to nobody | they leave, the part is given back or freed, the haul is deleted, or their account or the holder's is deleted or removed |
| Operations: the title, description, place, time and length, roles and their places, when one was cancelled, and the random account ID of who created it | shown with names to all members | it is removed from the list, 90 days after its planned end, or until there are 50 newer past ones from the same player, 100 from players who are gone, or 1,000 in all. The ID of a player who deletes their account or is removed is wiped at once |
| Sign-ups: the random account ID, the answer, the role, the ship if they named one, the start it was given for and the order of joining | shown with names to all members | they take it back or it is removed, the operation is deleted, or their account is deleted or removed |
| Activity log: what was done and when, with the random account IDs of who did it and to whom, and the titles of hauls and operations | shown with names to owners and to members who may see the log | 90 days, or 20,000 newer entries. The ID of a player who deletes their account or is let back in is wiped at once |
| Feedback reports: the random ID of each, the random account ID of who sent it, when, and whether it arrived. Nothing of what is in it | to pass none on twice, and for the limit of each member | 30 days, or the account is deleted. If a report is still on its way then, its ID and times stay without the account until it has arrived, for 30 days at most |
| When feedback reports came, without whose they were | for the limit of all together | a day |
| For deleted accounts: the random account ID, whether the player was removed and whether they were let back in | to delete them again after a restore | you delete `removed-accounts.txt` |

All members see each other's name, rank and when they joined, who is an owner, and all
[hauls](#hauls) with the names of who posted them, who has their parts and who is in their crews,
and all [operations](#operations) with who signed up for them. In the app they
also see who is online, except for members who chose to appear offline. The
members of one party see each other's squad and card.
Whoever posted a haul, has a part of it or is in the crew of one sees whether it has a party and how many are in it.

The pages for browsers set three cookies, all only for signing in: one for the way to
Discord and back, which lasts 10 minutes, one that keeps the browser signed in for 7 days,
and after a sign-in with a password one by which the server knows the browser for a year.
That one signs nobody in. The pages load nothing from anywhere else.

What is deleted is overwritten in the database file within an hour. Backups hold
the same as the database, so what is deleted is gone from them after 14 more backups,
which is normally 14 days. Your own snapshots keep it for as long as you keep
those. Only sign-ins, known browsers, invites and links for a new password are left out of
backups.

**The hashes of passwords are in the backups**, because nobody with a private account could
sign in after a restore without them. A password can't be read from its hash, but whoever
gets hold of a backup can try guesses on their own computer, without the server's limits.
Each guess takes a lot of memory and time, which protects good passwords but not simple ones.
So keep the backups as private as the database, and if a copy does get out, have everyone
with a private account change their password, also wherever else they use the same.

Not stored: who is online or was, parties, squads and cards, which haul a party is for, email
addresses, passwords themselves, IP addresses, messages, or anything from the game except the
[hauls](#hauls) that members post. IP addresses are held in memory for the limits on requests and on
wrong passwords, for an hour or two at most. Access to the player's Discord account is
given back right after reading the ID and name. [Feedback reports](#9-feedback-reports) are held in
memory only until they are passed on. What is in them is stored in your repository at GitHub, where
it stays until you delete it.

The server's log has no names, IDs, passwords or addresses of players. **Your reverse proxy's log is
another matter**: most write down each player's IP address and the address of each
page, including invite links and links for a new password. Turn its access log off for this host if you don't
want that.

Players can delete their account at any time, in the app or in a browser. The only owner can do so
after making somebody else an owner, or once nobody else has an account.

## Settings

| Name | |
| --- | --- |
| `PUBLIC_URL` | Required. `https://` and the host name players use. |
| `DISCORD_CLIENT_ID` | Required. In quotes. |
| `DISCORD_CLIENT_SECRET_FILE` | A file with the client secret. |
| `DISCORD_CLIENT_SECRET` | The client secret itself, instead of a file. TrueNAS then shows it in the app's settings. |
| `SERVER_NAME` | The name players see. Invite links also show it to who doesn't belong to the community. |
| `WEB_PORTAL` | `"on"` or `"off"`, in quotes: whether members can use [a browser](#7-the-page-for-browsers) too. Default `on`. |
| `PASSWORD_SIGN_IN` | `"on"` or `"off"`, in quotes: whether players can also have a [private account](#8-private-accounts), without Discord. Default `on`. |
| `FEEDBACK_REPOSITORY` | The private repository for [feedback reports](#9-feedback-reports), such as `octocat/feedback`. Without it and the token, there are none. |
| `FEEDBACK_TOKEN_FILE` | A file with the token for that repository. |
| `FEEDBACK_TOKEN` | The token itself, instead of a file. TrueNAS then shows it in the app's settings. |
| `TRUSTED_PROXIES` | Addresses or ranges of your reverse proxies, separated by commas. See [Which proxy to trust](#which-proxy-to-trust). Default: all private and loopback addresses. |
| `CLIENT_IP_HEADER` | The header with the player's address, if it isn't the last one in `X-Forwarded-For`. |
| `LISTEN` | Default `0.0.0.0:8080`. |
| `DATA_DIR` | Default `/data`. |

## Working on it

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --locked --all-targets --features test-discord -- -D warnings
cargo test --locked
cargo test --locked --features test-discord
```

`src/portal/` has the pages for browsers, which become part of the program.
`community-panel.js` and `haul-text.js` there are copies of the ones in the app's `web/`.

The tests use stand-ins for Discord and GitHub on 127.0.0.1, ports 5100 to 5149. The
feature `test-discord` lets the program itself use them, at the addresses in
`TEST_DISCORD_URL` and `TEST_GITHUB_URL`. The server sends its Discord secret and the
token for feedback reports there, so never release a build that has it.
