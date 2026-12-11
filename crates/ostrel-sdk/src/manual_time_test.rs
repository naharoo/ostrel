use super::*;

use std::pin::pin;

const WAIT: Wait = Wait::named("sdk-test-wait");
const OTHER: Wait = Wait::named("sdk-test-other");

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

fn is_ready<F: Future<Output = ()>>(future: &mut Pin<&mut F>) -> bool {
    matches!(
        future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(())
    )
}

#[test]
fn a_timer_is_asleep_only_once_it_is_polled_and_until_the_clock_reaches_it() {
    let manual = ManualTime::new();
    let time = manual.time();
    let mut sleep = time.sleep(WAIT, secs(3));
    let mut sleep = pin!(sleep.as_mut());
    assert_eq!(manual.asleep(WAIT), 0);
    assert!(!is_ready(&mut sleep));
    assert_eq!(manual.asleep(WAIT), 1);
    assert_eq!(manual.asleep(OTHER), 0);
    manual.advance(secs(2));
    assert!(!is_ready(&mut sleep));
    assert_eq!(manual.asleep(WAIT), 1);
    manual.advance(secs(1));
    assert!(is_ready(&mut sleep));
    assert_eq!(manual.asleep(WAIT), 0);
}

#[test]
fn a_timer_that_is_dropped_is_no_longer_asleep() {
    let manual = ManualTime::new();
    let time = manual.time();
    {
        let mut sleep = time.sleep(WAIT, secs(3));
        let mut sleep = pin!(sleep.as_mut());
        assert!(!is_ready(&mut sleep));
        assert_eq!(manual.asleep(WAIT), 1);
    }
    assert_eq!(manual.asleep(WAIT), 0);
}

#[test]
fn the_moments_timers_are_due_at_are_listed_earliest_first_by_name() {
    let manual = ManualTime::new();
    let time = manual.time();
    let mut late = time.sleep(WAIT, secs(9));
    let mut early = time.sleep(WAIT, secs(2));
    let mut elsewhere = time.sleep(OTHER, secs(1));
    let (mut late, mut early, mut elsewhere) = (
        pin!(late.as_mut()),
        pin!(early.as_mut()),
        pin!(elsewhere.as_mut()),
    );
    assert!(!is_ready(&mut late));
    assert!(!is_ready(&mut early));
    assert!(!is_ready(&mut elsewhere));
    assert_eq!(
        manual.due(WAIT),
        vec![Moment::after_start(secs(2)), Moment::after_start(secs(9))]
    );
    assert_eq!(manual.due(OTHER), vec![Moment::after_start(secs(1))]);
}

struct Counting(Arc<std::sync::atomic::AtomicUsize>);

impl std::task::Wake for Counting {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[test]
fn an_advance_wakes_only_the_timers_it_reaches() {
    let manual = ManualTime::new();
    let time = manual.time();
    let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let waker = Waker::from(Arc::new(Counting(Arc::clone(&woken))));
    let mut context = Context::from_waker(&waker);
    let mut near = time.sleep(WAIT, secs(1));
    let mut far = time.sleep(WAIT, secs(5));
    assert!(near.as_mut().poll(&mut context).is_pending());
    assert!(far.as_mut().poll(&mut context).is_pending());
    manual.advance(secs(2));
    assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn until_asleep_completes_once_the_count_of_timers_named_is_exactly_the_one_asked_for() {
    let manual = ManualTime::new();
    let time = manual.time();
    let mut first = time.sleep(WAIT, secs(3));
    let mut second = time.sleep(WAIT, secs(4));
    let first_polled = is_ready(&mut pin!(first.as_mut()));
    assert!(!first_polled);
    tokio::select! {
        biased;
        () = manual.until_asleep(WAIT, 1) => {}
        () = std::future::pending::<()>() => {}
    }
    let mut second = pin!(second.as_mut());
    assert!(!is_ready(&mut second));
    manual.until_asleep(WAIT, 2).await;
}

#[test]
fn a_timer_the_clock_has_reached_is_no_longer_asleep_before_it_is_polled_again() {
    let manual = ManualTime::new();
    let time = manual.time();
    let mut sleep = time.sleep(WAIT, secs(3));
    let mut sleep = pin!(sleep.as_mut());
    assert!(!is_ready(&mut sleep));

    manual.advance(secs(3));

    assert_eq!(manual.asleep(WAIT), 0);
    assert_eq!(manual.due(WAIT), Vec::new());
    assert!(is_ready(&mut sleep));
}

#[test]
fn a_timer_the_clock_has_not_reached_stays_asleep_when_another_is_reached() {
    let manual = ManualTime::new();
    let time = manual.time();
    let mut near = time.sleep(WAIT, secs(1));
    let mut far = time.sleep(WAIT, secs(5));
    let (mut near, mut far) = (pin!(near.as_mut()), pin!(far.as_mut()));
    assert!(!is_ready(&mut near));
    assert!(!is_ready(&mut far));

    manual.advance(secs(1));

    assert_eq!(manual.due(WAIT), vec![Moment::after_start(secs(5))]);
}

/// A loop that sleeps on a moment already reached, again and again, as a product loop with a bug does.
async fn sleeping_on_a_moment_already_reached(time: Time) {
    loop {
        time.sleep(WAIT, Duration::ZERO).await;
    }
}

#[test]
fn a_loop_of_timers_already_reached_leaves_the_runtime_a_turn_as_a_real_timer_does() {
    let manual = ManualTime::new();
    let time = manual.time();
    let (ended, answered) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime");
        runtime.block_on(async {
            let spinner = tokio::spawn(sleeping_on_a_moment_already_reached(time));
            tokio::task::yield_now().await;
            spinner.abort();
        });
        let _answered = ended.send(());
    });

    answered
        .recv_timeout(Duration::from_secs(10))
        .expect("another task of the runtime ran while the loop of reached timers spun");
}
