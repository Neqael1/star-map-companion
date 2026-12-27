# Community server for Star Map Companion

A small server that lets the players you invite sign in from Star Map Companion
with their Discord account. You run it yourself; there is no central one. The app
works as before without it.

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
the app out. Players still need an invite and a Discord sign-in. If its connector
(Newt) runs in Docker on the same machine, see the note on that
[below](#which-proxy-to-trust).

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

Open `https://starmap.example.org/v1/status`. It should show the name of your
community.

## 5. Become the owner and invite people

1. Open the app's log on TrueNAS (**Apps → star-map-server → Workloads**, the
   logs button). It has a link like
   `https://starmap.example.org/invite/ABCDEFGHJKMN`.
2. In Star Map Companion, choose **Community**, paste the link and sign in with
   Discord.

**Whoever uses that link first owns the community**, so use it yourself before
you show anyone the log. It works once and for 7 days. As long as there is no
owner, each start of the server makes a new link and ends the old one.

As the owner you can make invite links in the app, each for 1 to 50 people and
for 1 to 30 days. Send them only to the people they are meant for: anyone who
has a link can use it. You can delete a link, and you can remove a player, which
also keeps their Discord account from joining again. Removed players are listed
below the members. **Let back in** lifts that; they then need a new invite.

**When you remove somebody, also delete the invite links they could still have**,
and make new ones for the others. They can't use one with the same Discord
account, but they can with another, or pass it on. Do the same when somebody who
caused trouble deletes their account themselves: that doesn't block them, so any
link that still works lets them back in. If they do come back, remove them.

### If you lose your Discord account

Make a new owner's link in the shell of the machine:

```sh
sudo docker exec star-map-server /star-map-server owner-invite
```

Sign in with it as somebody new, or as an existing member, who then becomes an
owner. After that, remove the lost account in the app. Such a link also lets in
somebody who was removed.

## Updating

Change the version at the end of the `image:` line (**Apps → star-map-server →
Edit**) and save. Don't use `latest`, so that updates only happen when you want
them. Before a new version changes the database, it makes a backup whose name ends
in `-before-v2.db` or similar.

An older version refuses a database that a newer one has changed. To go back,
restore that backup with the older version, as described below.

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
     ghcr.io/neqael1/star-map-server:0.1.0 restore
   ```

3. Run the same command again with the name of the one you want at the end:

   ```sh
   sudo docker run --rm --network none -v /mnt/tank/apps/star-map/data:/data \
     ghcr.io/neqael1/star-map-server:0.1.0 restore community-2026-12-27-001500.db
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
  remove them again if they turn up.
- Players who joined after the backup need a new invite.

## What is stored about players

| What | Why | Until |
| --- | --- | --- |
| Discord ID | to recognise the player at the next sign-in | the account is deleted |
| Discord display name, as of the last sign-in | to show who is in the community | the account is deleted |
| A random account ID and the role (owner or member) | | the account is deleted |
| When the player joined | shown to owners | the account is deleted |
| The day the player was last seen, without a time | shown to owners | the account is deleted |
| Per signed-in device: a hash of its key, what kind of device it is (such as "Windows PC") and the day it was last used | to keep it signed in | signing out, or 90 days without use |
| Invites: the code, how many uses are left, when it ends and which owner made it | | it is used up, deleted or has ended |
| For removed players: the Discord ID, the display name, the random account ID and the day they were removed | to keep them from joining again, and to list them for owners | an owner lets them back in |
| For deleted accounts: the random account ID, whether the player was removed and whether they were let back in | to delete them again after a restore | you delete `removed-accounts.txt` |

What is deleted is overwritten in the database file within an hour. Backups hold
the same as the database, so what is deleted is gone from them after 14 more backups,
which is normally 14 days. Your own snapshots keep it for as long as you keep
those.

Not stored: email addresses, passwords, IP addresses, messages, or anything from
the game. IP addresses are held in memory for the limits on requests, for an hour
or two at most. Access to the player's Discord account is
given back right after reading the ID and name.

The server's log has no names, IDs or addresses of players. **Your reverse proxy's log is
another matter**: most write down each player's IP address and the address of each
page, including invite links. Turn its access log off for this host if you don't
want that.

Players can delete their account in the app at any time. The only owner can do so
once nobody else has an account.

## Settings

| Name | |
| --- | --- |
| `PUBLIC_URL` | Required. `https://` and the host name players use. |
| `DISCORD_CLIENT_ID` | Required. In quotes. |
| `DISCORD_CLIENT_SECRET_FILE` | A file with the client secret. |
| `DISCORD_CLIENT_SECRET` | The client secret itself, instead of a file. TrueNAS then shows it in the app's settings. |
| `SERVER_NAME` | The name players see. |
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

The tests use a stand-in for Discord on 127.0.0.1, ports 5100 to 5149. The feature
`test-discord` lets the program itself use one, at the address in
`TEST_DISCORD_URL`. The server sends its Discord secret there, so never release a
build that has it.
