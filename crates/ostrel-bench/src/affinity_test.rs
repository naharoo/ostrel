use std::process::{Child, Command};

use crate::affinity::{
    AffinityError, StatusError, allowed, allowed_of_status, check_confirmed, confirm, pin,
};
use crate::cpu_plan::CpuListError;

struct Sleeper(Child);

impl Sleeper {
    fn start() -> Self {
        Self(
            Command::new("sleep")
                .arg("600")
                .spawn()
                .expect("sleep starts"),
        )
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

fn own_cpus() -> Vec<usize> {
    let status = std::fs::read_to_string("/proc/self/status").expect("the status is readable");
    allowed_of_status(&status).expect("the status says which CPUs")
}

#[test]
fn the_status_of_a_thread_says_which_cpus_it_may_use() {
    let status = "Name:\tnode\nCpus_allowed:\tf\nCpus_allowed_list:\t0-1,5\nMems_allowed:\t1\n";

    assert_eq!(allowed_of_status(status).unwrap(), [0, 1, 5]);
}

#[test]
fn a_status_without_the_line_is_refused() {
    assert_eq!(
        allowed_of_status("Name:\tnode\nCpus_allowed:\tf\n"),
        Err(StatusError::NoAllowedLine)
    );
}

#[test]
fn a_status_whose_line_is_not_a_list_is_refused() {
    assert_eq!(
        allowed_of_status("Cpus_allowed_list:\tx\n"),
        Err(StatusError::NotAList(CpuListError::Malformed {
            list: "x".to_owned(),
            piece: "x".to_owned()
        }))
    );
}

#[test]
fn a_limit_is_confirmed_when_every_thread_has_exactly_the_cpus() {
    let threads = [(10, vec![2, 3]), (11, vec![2, 3])];

    assert_eq!(check_confirmed(10, &[2, 3], &threads), Ok(()));
}

#[test]
fn a_thread_with_other_cpus_leaves_the_limit_unconfirmed_and_is_named() {
    let threads = [(10, vec![2, 3]), (11, vec![0, 1, 2, 3])];

    let error = check_confirmed(10, &[2, 3], &threads).unwrap_err();

    assert_eq!(
        error,
        AffinityError::NotConfirmed {
            pid: 10,
            thread: 11,
            found: "0-3".to_owned(),
            expected: "2-3".to_owned()
        }
    );
    assert_eq!(
        error.to_string(),
        "the limit of process 10 is not confirmed: thread 11 may run on 0-3, not on 2-3"
    );
}

#[test]
fn a_thread_with_fewer_cpus_than_expected_is_not_confirmed_either() {
    assert_eq!(
        check_confirmed(10, &[2, 3], &[(10, vec![2])]),
        Err(AffinityError::NotConfirmed {
            pid: 10,
            thread: 10,
            found: "2".to_owned(),
            expected: "2-3".to_owned()
        })
    );
}

#[test]
fn a_process_with_no_thread_to_read_is_not_confirmed() {
    assert_eq!(
        check_confirmed(10, &[2, 3], &[]),
        Err(AffinityError::NoThreads { pid: 10 })
    );
}

#[test]
fn a_running_process_is_limited_to_a_cpu_and_reads_back_as_limited() {
    let sleeper = Sleeper::start();
    let wide = own_cpus();
    assert_eq!(
        allowed(sleeper.pid()).unwrap(),
        [(sleeper.pid(), wide.clone())]
    );
    let first = *wide.first().expect("the harness may use a CPU");

    pin(sleeper.pid(), &[first]).unwrap();

    assert_eq!(
        allowed(sleeper.pid()).unwrap(),
        [(sleeper.pid(), vec![first])]
    );
    assert_eq!(confirm(sleeper.pid(), &[first]), Ok(()));
}

#[test]
fn a_limit_other_than_the_one_applied_is_not_confirmed() {
    let sleeper = Sleeper::start();
    let wide = own_cpus();
    let first = *wide.first().expect("the harness may use a CPU");
    pin(sleeper.pid(), &[first]).unwrap();

    let error = confirm(sleeper.pid(), &wide).unwrap_err();

    assert_eq!(
        error,
        AffinityError::NotConfirmed {
            pid: sleeper.pid(),
            thread: sleeper.pid(),
            found: first.to_string(),
            expected: crate::cpu_plan::format_cpu_list(&wide),
        }
    );
}

#[test]
fn a_cpu_the_machine_does_not_have_is_refused_with_what_taskset_said() {
    let sleeper = Sleeper::start();
    let missing = own_cpus().last().copied().expect("a CPU") + 1;

    let error = pin(sleeper.pid(), &[missing]).unwrap_err();

    assert_eq!(
        error,
        AffinityError::Pin {
            pid: sleeper.pid(),
            cpus: missing.to_string(),
            reason: format!(
                "taskset: failed to set pid {}'s affinity: Invalid argument",
                sleeper.pid()
            ),
        }
    );
}

#[test]
fn a_process_that_is_gone_cannot_be_read() {
    let gone = {
        let sleeper = Sleeper::start();
        sleeper.pid()
    };

    let error = allowed(gone).unwrap_err();

    assert_eq!(
        error,
        AffinityError::Unreadable {
            pid: gone,
            reason: format!("No such file or directory (os error 2) reading /proc/{gone}/task"),
        }
    );
}
