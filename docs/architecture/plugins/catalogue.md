# Catalogue and federation

## `GET /plugins`

`GET /plugins` lists the plugins that are on. Each has:

- its name and description;
- its community settings fields;
- the permissions its principal asks for;
- whether it runs in DMs;
- whether it may note things on people's profiles (`annotatesUsers`, granted `users.annotate`).
  `GET /users/{user}/annotations` answers only those plugins' notes, so a client whose catalogue
  lists none reads nothing there;
- its messages in the reader's language (a pseudo-locale is made from its default language);
- each kind of channel it declares (see
  [Channel types and views](channel-types-and-views.md#in-the-catalogue)).

Clients draw annotations, `alteredBy`, and settings forms from it.

## Federation

The deployment's document and `GET /auth/methods` name each plugin that is on as a capability
(`app::federation::protocol::with_plugins`).
