# Uploads

An original is uploaded as `app::attachment` and `app::media_store` describe. The client uploads
straight to storage on a signed URL, then confirms the upload.

## Steps

1. The client declares the file's type and size. `byteSize` is required, and at most
   `[media] max_attachment_bytes`.
2. Starting the upload records its bytes against the uploader's [quota](#upload-quota).
3. The upload URL is signed for exactly that size and for one `Content-Type` (`contentType` on the
   handle; see [Stored type](#stored-type)).
4. Confirming refuses, deleting it, an upload over the limit.
5. Confirming moves the upload into place with that type and a `Content-Disposition`: `inline` or
   `attachment`, with the file's name. SeaweedFS's read path ignores it and gives its own.
6. The copy names only the object it weighed, by its `ETag` (`x-amz-copy-source-if-match`). So a
   second upload to the same URL between the weighing and the copy is weighed afresh rather than
   copied unweighed.
7. Confirming a picture, SVG, or video queues its preview (see
   [Making previews](making-previews.md)).
8. Confirming sets going any message that was sent before the upload ended and waited only for it
   (see [Sent before its files arrive](sent-before-uploaded.md)).

What an attachment shows and whether it is a spoiler can be set from the moment it is reserved
(`PATCH /attachments/{attachment}`), so a message sent while it uploads carries them.

An upload that failed, or whose URL expired before it began, is given another URL for the same
attachment by `POST /attachments/{attachment}/renew`
([Sending a file again](sent-before-uploaded.md#sending-a-file-again)).

## How readers get its record

The wire record (`Attachment`) is made by one function, `app::attachment::Attachment::record`, for
every route that gives it:

- `GET /attachments/{attachment}`, and every read that sideloads a message's files under
  `included.attachments`;
- the `create` event of the message that sends it, which carries its files' records under
  `included.attachments` beside the message (`MessageIncluded`, through `message_gen`'s
  `create_included`). `app::message::publish_created` reads them in the posting's transaction, so a
  reader shows the files without reading them, which a read sent on the event could do before the
  post commits and find nothing.

Nothing about an upload is published while it is only uploaded, or offered in a message still held:
its record goes out only with the message that sends it, in that message's transaction, to those who
may view its channel. A file taken back before the message is posted is never seen by anyone else.

## Stored type

The `Content-Type` the URL is signed for is:

- the declared type's essence, when it is among `app::attachment::INLINE_TYPES` (pictures, video,
  and sound browsers play, plain text, PDF). Its parameters are dropped, but for a plain text's
  `charset`.
- otherwise `application/octet-stream`.

**Why:** the anonymous-read path serves objects with the type they were stored with, and a browser
opening an HTML page, an SVG, or XML from it would run what it holds.

The record keeps the declared type. Apps show it, and it decides whether a preview is made. The
record's `inline` says which of the two the original is served as (`app::attachment::shown_inline`),
so apps show a picture served to be saved, an SVG among them, by its preview alone
([SVGs](svgs.md#what-apps-show)).

## Limits

| Limit                   | Value                                                 | Where                                      |
| ----------------------- | ----------------------------------------------------- | ------------------------------------------ |
| Attachment size         | `[media] max_attachment_bytes`                        | Signed into the URL, checked on confirming |
| File name               | 255 characters                                        | `app::attachment::MAX_FILE_NAME_CHARS`     |
| Declared type           | 255 bytes of printable ASCII with no commas or quotes | `MAX_MIME_TYPE_BYTES`, `declarable`        |
| Attachments per message | 50                                                    | `app::message::MAX_ATTACHMENTS`            |

- The type rule means nothing the uploader writes after the essence, such as
  `text/plain;x=,text/html`, can reach the header a browser reads as several types.
- The attachment count is checked with the rest in `ensure_attachments_ready`, as a message is sent,
  held, or edited (`messageTooManyAttachments`). The message box uploads no more than 50.

## Upload quota

Each person may upload at most the deployment setting `upload_quota_gib` (25 GiB; 0 sets no limit)
in any 24 hours, attachments and icons together (`app::upload_quota`).

- A bot's uploads count toward its owner's quota (`upload_quota::charged_account`), so an owner with
  many bots has one quota rather than one for each.
- Starting an upload records the bytes its URL is signed for in `upload_usage`, under the account it
  is charged to, under a lock on that account's row. Another URL for the same upload
  (`renew_upload`) records them again.
- The record stands whatever then becomes of the upload (confirmed, sent, deleted, or swept). So
  deleting files does not make room.
- An upload that would pass the quota is refused with `429` `uploadQuotaExceeded`.
  - Its `detail` names the quota and how long until there is room for the file.
  - Its `Retry-After` says the same in seconds. There is none when the file alone is larger than the
    quota.
- Records older than a day are pruned with the upload sweep.
