//! Several clients that send at the moment a session moves, with what holds a session back
//! in a real host.

use super::*;

/// Moves a session as a host does: only one that has done nothing, with what waits in it.
struct Mover {
    old: Arc<Owner>,
    new: Arc<Owner>,
    goes: Mutex<Option<Goes>>,
    /// How often the runtime may do something else while it is at it.
    slow: usize,
}

#[async_trait]
impl Placing for Mover {
    async fn place(&self, _: &Arc<dyn SessionHandle>, _: &Asker) -> Result<Goes> {
        let Some(held) = self.old.closer.hold().await else {
            return Ok(Goes::Nowhere(None));
        };
        wait(self.slow).await;
        let there = self.new.closer.hold().await.expect("it is new");
        held.hand_on(&there).await;
        Ok(self.goes.lock().unwrap().take().expect("it moves once"))
    }
}

async fn wait(turns: usize) {
    for _ in 0..turns {
        tokio::task::yield_now().await;
    }
}

/// Answer whatever `host` asks its model.
fn answering(host: &Host) -> JoinHandle<()> {
    let model = Arc::clone(&host.model);
    tokio::spawn(async move {
        for n in 0.. {
            loop {
                let called = model.called.notified();
                if model.asked.lock().unwrap().len() > n {
                    break;
                }
                called.await;
            }
            model.say(n, "done").await;
        }
    })
}

/// How each round is put together, so that a failing one can be told.
fn turns(round: usize, of: usize) -> usize {
    (round * (2 * of + 7) + of) % 41
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_lost_or_sent_twice_whenever_it_is_sent() {
    let (mut stayed, mut went) = (0, 0);
    for round in 0..300 {
        let two = Two::new();
        let goes = two.mover.goes.lock().unwrap().remove(0).expect("a session");
        let mover = Arc::new(Mover {
            old: Arc::clone(&two.old.owner),
            new: Arc::clone(&two.new.owner),
            goes: Mutex::new(Some(goes)),
            slow: turns(round, 5),
        });
        let mut old = Host::clone(&two.old);
        let session = Arc::clone(&old.session);
        old.server = Server::new(session, old.owner.frontend(), "1.2.3").placed_by(mover);
        // Nobody unlocks the key of the old one in some rounds, so what it is sent waits in it.
        let locked = (round % 3 == 0).then(|| two.old.model.key.try_lock().expect("it is new"));
        let speaking = [answering(&two.old), answering(&two.new)];

        let surface = old.join().await;
        let asks = {
            let new = Host::clone(&two.new);
            tokio::spawn(async move {
                wait(turns(round, 0)).await;
                let settled = surface.client.call(Place::default()).await?;
                let first = SendInput::new("asked");
                if settled.moved.is_none() {
                    return surface.client.call(first).await.map(drop);
                }
                let there = new.join().await;
                let from = Place::default().with_from(Some("sess_connection".into()));
                there.client.call(from).await?;
                there.client.call(first).await.map(drop)
            })
        };
        // Two that do not ask first.
        let mut others = Vec::new();
        for (other, name) in ["b", "c"].into_iter().enumerate() {
            let surface = old.join().await;
            others.push(tokio::spawn(async move {
                wait(turns(round, 1 + other)).await;
                let send = |text: String| async {
                    // One steers, so that both ways to say something are raced.
                    if name == "b" {
                        surface.client.call(SendInput::new(text)).await.map(drop)
                    } else {
                        surface.client.call(SteerInput::new(text)).await.map(drop)
                    }
                };
                let second = async {
                    wait(turns(round, 3 + other)).await;
                    send(format!("{name}2")).await
                };
                let (first, second) = tokio::join!(send(format!("{name}1")), second);
                first.and(second)
            }));
        }
        others.push(asks);
        for sent in others {
            answered(sent)
                .await
                .unwrap_or_else(|error| panic!("round {round}: {error}"));
        }
        // One that comes to the old one now is sent along if it moved.
        let mut late = old.join().await;
        let all = || [read(&two.old), read(&two.new)].concat().len() >= 5;
        eventually("everything is read", all).await;
        let (here, there) = (read(&two.old), read(&two.new));
        let read = if here.is_empty() {
            went += 1;
            let told = late.next().await;
            assert!(matches!(told, Some(HostSaid::Moved(..))), "{told:?}");
            there
        } else {
            stayed += 1;
            assert!(there.is_empty(), "round {round}: {here:?} and {there:?}");
            here
        };
        let mut once = read.clone();
        once.sort();
        assert_eq!(once, ["asked", "b1", "b2", "c1", "c2"], "round {round}");
        // A message that steers goes to whichever turn is running, wherever the session is.
        let at = |text: &str| read.iter().position(|read| read == text);
        assert!(at("b1") < at("b2"), "round {round}: {read:?}");
        drop(locked);
        speaking.iter().for_each(JoinHandle::abort);
    }
    assert!(stayed > 0 && went > 0, "{stayed} stayed and {went} went");
}
