//! Where a browser keeps the reader's font library: the IndexedDB database the TypeScript client
//! keeps it in (`theme/fontLibrary.ts`), so fonts added in either are in both. Each face is an
//! object in `faces` by its `id`, read and written here as JSON, and its file an `ArrayBuffer` in
//! `files` under that id.

use super::{said, window};
use futures::channel::oneshot;
use js_sys::{ArrayBuffer, Uint8Array};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    IdbDatabase, IdbObjectStoreParameters, IdbOpenDbRequest, IdbRequest, IdbTransaction,
    IdbTransactionMode,
};

const DATABASE: &str = "aspen-fonts";
const FACES: &str = "faces";
const FILES: &str = "files";

/// What a change leaves out and puts in, worked out from the faces kept (`change`).
pub struct Change<T> {
    /// The ids of the faces forgotten, with their files.
    pub gone: Vec<String>,
    /// The faces kept from now on, each as JSON with its id and its file.
    pub added: Vec<(String, String, Vec<u8>)>,
    /// What the change answers once it is written.
    pub answer: T,
}

/// Every face kept, as JSON.
pub async fn faces() -> Result<Vec<String>, String> {
    on_the_pages_queue(async {
        let database = open().await?;
        let transaction = begin(&database, FACES.into(), IdbTransactionMode::Readonly)?;
        all_faces(&transaction).await
    })
    .await
}

/// The file kept under each of `ids`, in their order, `None` for one that is not there.
pub async fn files(ids: Vec<String>) -> Result<Vec<Option<Vec<u8>>>, String> {
    on_the_pages_queue(async move {
        let database = open().await?;
        let mut files = Vec::new();
        for id in ids {
            let transaction = begin(&database, FILES.into(), IdbTransactionMode::Readonly)?;
            let store = transaction.object_store(FILES).map_err(said)?;
            let file = settled(store.get(&id.into()).map_err(said)?).await?;
            files.push(
                file.dyn_ref::<ArrayBuffer>()
                    .map(|file| Uint8Array::new(file).to_vec()),
            );
        }
        Ok(files)
    })
    .await
}

/// Changes the library as `deciding` says of the faces it holds, whole or not at all: they are
/// read and changed in one transaction, which another tab's change waits for.
pub async fn change<T: 'static>(
    deciding: impl FnOnce(Vec<String>) -> Result<Change<T>, String> + 'static,
) -> Result<T, String> {
    on_the_pages_queue(async move {
        let database = open().await?;
        let names = js_sys::Array::of2(&FACES.into(), &FILES.into());
        let transaction = begin(&database, names.into(), IdbTransactionMode::Readwrite)?;
        let ending = Ending::of(&transaction);
        let written: Result<T, String> = async {
            let change = deciding(all_faces(&transaction).await?)?;
            write(&transaction, &change).map_err(said)?;
            Ok(change.answer)
        }
        .await;
        if written.is_err() {
            let _ = transaction.abort();
        }
        let ended = ending.come().await;
        let answer = written?;
        ended?;
        Ok(answer)
    })
    .await
}

fn write<T>(transaction: &IdbTransaction, change: &Change<T>) -> Result<(), JsValue> {
    let faces = transaction.object_store(FACES)?;
    let files = transaction.object_store(FILES)?;
    for id in &change.gone {
        faces.delete(&id.into())?;
        files.delete(&id.into())?;
    }
    for (id, face, file) in &change.added {
        faces.put(&js_sys::JSON::parse(face)?)?;
        let file = Uint8Array::from(file.as_slice()).buffer();
        files.put_with_key(&file, &id.into())?;
    }
    Ok(())
}

/// Asks the browser not to clear what the page keeps when it runs short of room, which it may
/// decline; only a secure context may ask.
pub async fn keep() {
    let Ok(window) = window() else {
        return;
    };
    if window.is_secure_context()
        && let Ok(asked) = window.navigator().storage().persist()
    {
        let _ = JsFuture::from(asked).await;
    }
}

/// Runs `work` where a promise's continuation runs in the same microtask checkpoint as the event
/// that settled it: a transaction takes requests only until then, and ends before a task of the
/// app's own executor would run.
async fn on_the_pages_queue<T: 'static>(
    work: impl Future<Output = Result<T, String>> + 'static,
) -> Result<T, String> {
    let (done, doing) = oneshot::channel();
    spawn_local(async move {
        let _ = done.send(work.await);
    });
    doing.await.map_err(|_| "the page is closing".to_owned())?
}

async fn open() -> Result<IdbDatabase, String> {
    let factory = window()?
        .indexed_db()
        .map_err(said)?
        .ok_or("this page has no IndexedDB")?;
    let request: IdbOpenDbRequest = factory.open_with_u32(DATABASE, 1).map_err(said)?;
    let creating = request.clone();
    let create = Closure::once(move || {
        let made = (|| {
            let database: IdbDatabase = creating.result()?.unchecked_into();
            let by_id = IdbObjectStoreParameters::new();
            by_id.set_key_path(&"id".into());
            database.create_object_store_with_optional_parameters(FACES, &by_id)?;
            database.create_object_store(FILES)?;
            Ok(())
        })();
        if let Err(error) = made {
            log::error!("making the font library: {}", said(error));
        }
    });
    request.set_onupgradeneeded(Some(create.as_ref().unchecked_ref()));
    Ok(settled(request.unchecked_into()).await?.unchecked_into())
}

fn begin(
    database: &IdbDatabase,
    stores: JsValue,
    mode: IdbTransactionMode,
) -> Result<IdbTransaction, String> {
    database
        .transaction_with_str_sequence_and_mode(&stores, mode)
        .map_err(said)
}

async fn all_faces(transaction: &IdbTransaction) -> Result<Vec<String>, String> {
    let store = transaction.object_store(FACES).map_err(said)?;
    let faces = settled(store.get_all().map_err(said)?).await?;
    js_sys::Array::from(&faces)
        .iter()
        .map(|face| {
            js_sys::JSON::stringify(&face)
                .map(String::from)
                .map_err(said)
        })
        .collect()
}

/// What `request` comes to.
async fn settled(request: IdbRequest) -> Result<JsValue, String> {
    let (settle, settling) = oneshot::channel();
    let settle = Rc::new(RefCell::new(Some(settle)));
    let answered = request.clone();
    let on_settled = Closure::<dyn FnMut()>::new(move || {
        if let Some(settle) = settle.borrow_mut().take() {
            let result = answered.result().map_err(|_| {
                answered
                    .error()
                    .ok()
                    .flatten()
                    .map_or_else(|| "it failed".to_owned(), |error| error.message())
            });
            let _ = settle.send(result);
        }
    });
    request.set_onsuccess(Some(on_settled.as_ref().unchecked_ref()));
    request.set_onerror(Some(on_settled.as_ref().unchecked_ref()));
    settling.await.map_err(|_| "the page is closing")?
}

/// What a transaction comes to, listened for from before it can end.
struct Ending {
    ended: oneshot::Receiver<Result<(), String>>,
    /// Called as the transaction ends, so held until it has.
    _listener: Closure<dyn FnMut(web_sys::Event)>,
}

impl Ending {
    fn of(transaction: &IdbTransaction) -> Self {
        let (end, ended) = oneshot::channel();
        let mut end = Some(end);
        let ending = transaction.clone();
        let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
            if let Some(end) = end.take() {
                let _ = end.send(if event.type_() == "complete" {
                    Ok(())
                } else {
                    Err(ending
                        .error()
                        .map_or_else(|| "it was undone".to_owned(), |error| error.message()))
                });
            }
        });
        transaction.set_oncomplete(Some(listener.as_ref().unchecked_ref()));
        transaction.set_onabort(Some(listener.as_ref().unchecked_ref()));
        Ending {
            ended,
            _listener: listener,
        }
    }

    async fn come(self) -> Result<(), String> {
        self.ended.await.map_err(|_| "the page is closing")?
    }
}
