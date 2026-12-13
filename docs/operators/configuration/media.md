# Media storage

Attachments, what types they are served as, link previews, and the object storage they are kept in.
Previews of pictures and videos are on [Previews](previews.md).

## `[media]`

| Setting                | Default               |                                                                                                             |
| ---------------------- | --------------------- | ----------------------------------------------------------------------------------------------------------- |
| `max_attachment_bytes` | `268435456` (256 MiB) | The largest file anyone may attach. Icons are held to 8 MiB and custom emoji to 256 KiB whatever this says. |

### What storage must support

- Apps declare a file's size when they ask to upload it. The upload URL is signed for exactly that
  size, so storage refuses more.
- Storage must give uploads an `ETag`.
- Storage must honour `x-amz-copy-source-if-match` when copying.
- SeaweedFS and S3 both do.

### What types files are served as

Attachments are served from `public_base_url` as what they are only when they are one of these:

- pictures, video, or sound in the formats browsers play
- plain text
- PDF

They are then served as that type alone, with none of the parameters the sender's app added, except
a plain text's `charset`.

Anything else (an HTML page, an SVG, XML, a script, an archive):

- is uploaded and stored as `application/octet-stream`
- gets `Content-Disposition: attachment` where the store keeps it, so a browser saves it rather than
  opening it at your media address
- still shows in apps with the type its sender's system gave it.

Icons may only be PNG, JPEG, WebP, or GIF. The pictures of link previews are kept only when they are
one of those; a page whose picture is an SVG is previewed without it.

### Link previews

The server fetches the pages messages link to, and their pictures, to show previews of them.

- It reaches only public addresses, and only their ports 80 and 443.
- So a link to another port of a public host (your own server's NATS, PostgreSQL, or metrics, at its
  public address) is shown without a preview. Keep those services off public interfaces all the
  same.
- Each server fetches at most 64 pages or pictures at once, and previews at most two of one author's
  messages at once; a third sent meanwhile is shown without previews.
- One site (a registrable domain: `example.com` with all its subdomains) may take at most an eighth
  of that fetching, 480 seconds of it a minute, counted by how long its pages and pictures took. A
  link to a site that has spent its share waits for it to refill, without taking a place from links
  to other sites.
- A link not previewed within 15 seconds of its message being sent is shown without a preview.

## `[media.s3]`

Where attachments, icons, avatars, and link preview images are kept. Clients upload straight to
storage with short-lived URLs the server signs, and download from a public path. Two of these
addresses (`public_endpoint` and `public_base_url`) are the clients' and must be reachable by them.

| Setting                    | Default                             |                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| -------------------------- | ----------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `endpoint`                 | `http://127.0.0.1:3900`             | The S3 API, as this server reaches it.                                                                                                                                                                                                                                                                                                                                                                                                      |
| `public_endpoint`          | `endpoint`                          | The S3 API as clients reach it; the upload URLs they are handed name it. It must allow uploads by [CORS](#cors-for-uploads).                                                                                                                                                                                                                                                                                                                |
| `public_base_url`          | `http://127.0.0.1:3902/aspen-media` | Where clients download objects. It must be a [read-only path](#the-read-path) at an origin of its own.                                                                                                                                                                                                                                                                                                                                      |
| `bucket`                   | `aspen-media`                       |                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `region`                   | `garage`                            | Whatever your storage expects; many accept any.                                                                                                                                                                                                                                                                                                                                                                                             |
| `access_key`, `secret_key` | none                                | A key pair that may read, write, delete, and list in the bucket. Give both, or neither: without them the server takes its credentials as AWS's own tools do, from the `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY` environment variables, then from the role of the ECS task or EC2 machine it runs on. That role needs the same permissions. A server at a public `https` address refuses the key pair `docker-compose.yaml` publishes. |
| `upload_url_ttl_seconds`   | `900`                               | How long an upload URL works.                                                                                                                                                                                                                                                                                                                                                                                                               |
| `[media.s3.tls] ca_file`   |                                     | PEM authorities this server trusts besides the system's, for an `https` `endpoint`. See [`[media.s3.tls]`](#medias3tls).                                                                                                                                                                                                                                                                                                                    |

### `[media.s3.tls]`

- `ca_file` is for storage with a certificate from your own authority, such as storage on a private
  network.
- It applies only to `endpoint`. Clients reach `public_endpoint` and `public_base_url` with their
  own trust, so give those certificates clients trust.
- The S3 client presents no client certificate.

### CORS for uploads

`public_endpoint` must allow `PUT`, with `Content-Type`, by CORS from:

- `public_url`'s origin
- `null`, for the desktop app
- `capacitor://localhost` and `https://localhost`, for the mobile apps

Allowing any origin also works. Leaving `public_endpoint` out suits only clients on the server's own
machine.

### The read path

`public_base_url` is an anonymous read path on the bucket, such as a website endpoint or a CDN.

- It allows reading objects and nothing else: no listing, no writes.
- It lets any origin read them (`Access-Control-Allow-Origin: *`), as the apps do to save or copy a
  picture.
- **Never a SeaweedFS filer.**
- It is at an origin of its own.
- It sends `X-Content-Type-Options: nosniff`.
- The server itself never needs to reach it.
- It is `https`, as is `public_endpoint`. Clients load and upload over `https` alone, except a
  development build of the client at `localhost`.

[The storage's read path](../installing/storage-read-path.md) says how to set it up, and how to
check it.

### The `uploads/` prefix

1. An upload URL writes under `uploads/`, never where readers fetch from.
2. Confirming the upload has the store copy the file into place.
3. Each server deletes what is left under `uploads/` an hour after its URL expired.

A lifecycle rule on your storage expiring `uploads/` after a day does no harm.

## `[media.directory]`

Keeps the files in a directory of this machine instead of S3, for a deployment that is one API
server. That server serves them itself, at an address of their own. Given, `[media.s3]` is not read.

| Setting                  | Default         |                                                                                                                                                                                        |
| ------------------------ | --------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `path`                   | none, required  | The directory the files are kept in. The server makes it, readable by its own user alone. Back it up with the database.                                                                |
| `public_base_url`        | none, required  | Where the files are served, such as `https://media.example.org`: an origin alone, `https` unless it is this machine, and never `public_url`'s own. Point that name at this server too. |
| `upload_url_ttl_seconds` | `900` (15 min.) | How long an upload URL may be used.                                                                                                                                                    |

- The files are served at their own origin so that a file a browser opens cannot act as the web
  client. The server refuses to start with `public_base_url` at `public_url`'s origin.
- The server answers that name with the files alone: the public prefixes to anyone, uploads to the
  URLs it signs, and the files kept as evidence to the URLs it gives reviewers. Every answer forbids
  the browser to run what it holds.
- Upload URLs are signed with a key the server holds in memory alone, so a restart ends the uploads
  under way. Apps upload those files again.
- An upload is not cut off by `[connections] request_seconds`, so a large file over a slow
  connection completes. A connection with nothing happening on it still closes after `idle_seconds`.

### Moving files from a directory into S3

`aspen-chat-server storage import DIR` uploads a directory of files kept as `[media.directory]`
keeps them (a directory holding `objects/` and `meta/`, or an
[Ultra Lite export](../ultra-lite/leaving.md)) into the bucket `[media.s3]` names, each with the
type and disposition it is served with, checking each by its size once there. A file already in the
bucket at its size is left as it is, so an import that stopped is finished by running it again.
`--concurrency` (8) is how many files are uploaded at once. Uploads that were never confirmed are
left behind.
