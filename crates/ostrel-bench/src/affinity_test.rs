use std::process::{Child, Command};

use crate::affinity::{
    AffinityError, StatusError, allowed, allowed_in, allowed_of_status, check_confirmed, confirm,
    pin, taskset_command,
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

/// Beyond the `CONFIG_NR_CPUS` of any kernel.
const NO_KERNEL_HAS_THIS_CPU: usize = 1_000_000;

#[test]
fn a_cpu_no_machine_has_is_refused_with_the_error_of_the_harness_and_what_taskset_said() {
    let sleeper = Sleeper::start();

    let error = pin(sleeper.pid(), &[NO_KERNEL_HAS_THIS_CPU]).unwrap_err();

    let AffinityError::Pin { pid, cpus, reason } = error else {
        panic!("expected a refused limit, got {error:?}");
    };
    assert_eq!(pid, sleeper.pid());
    assert_eq!(cpus, "1000000");
    assert_eq!(
        reason,
        format!("taskset: failed to set pid {pid}'s affinity: Invalid argument")
    );
}

#[test]
fn taskset_is_asked_in_the_c_locale_so_that_what_it_says_does_not_depend_on_the_machine() {
    let command = taskset_command(42, "0-1");

    assert_eq!(command.get_program(), "taskset");
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        ["-a", "-p", "-c", "0-1", "42"]
    );
    assert_eq!(
        command
            .get_envs()
            .map(|(name, value)| (name.to_owned(), value.map(std::ffi::OsStr::to_owned)))
            .collect::<Vec<_>>(),
        [(
            std::ffi::OsString::from("LC_ALL"),
            Some(std::ffi::OsString::from("C"))
        )]
    );
}

struct ProcRoot(std::path::PathBuf);

impl ProcRoot {
    fn new(test: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ostrel-bench-{test}-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&root));
        std::fs::create_dir_all(&root).expect("the root is created");
        Self(root)
    }

    fn thread(&self, pid: u32, thread: &str, status: &str) {
        let dir = self.0.join(pid.to_string()).join("task").join(thread);
        std::fs::create_dir_all(&dir).expect("the thread directory is created");
        std::fs::write(dir.join("status"), status).expect("the status is written");
    }
}

impl Drop for ProcRoot {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

#[test]
fn a_process_a_proc_root_has_not_cannot_be_read() {
    let root = ProcRoot::new("a_process_a_proc_root_has_not");

    let error = allowed_in(&root.0, 4_242).unwrap_err();

    assert_eq!(
        error,
        AffinityError::Unreadable {
            pid: 4_242,
            reason: format!(
                "No such file or directory (os error 2) reading {}/4242/task",
                root.0.display()
            ),
        }
    );
}

#[test]
fn the_threads_of_a_process_are_read_in_thread_order_and_entries_that_are_no_thread_are_skipped() {
    let root = ProcRoot::new("the_threads_of_a_process_are_read");
    root.thread(9, "12", "Name:\tx\nCpus_allowed_list:\t4-5\n");
    root.thread(9, "9", "Name:\tx\nCpus_allowed_list:\t0\n");
    root.thread(9, "self", "Cpus_allowed_list:\t7\n");

    assert_eq!(
        allowed_in(&root.0, 9).unwrap(),
        [(9, vec![0]), (12, vec![4, 5])]
    );
}

#[test]
fn a_thread_whose_status_names_no_cpus_is_unreadable() {
    let root = ProcRoot::new("a_thread_whose_status_names_no_cpus");
    root.thread(9, "9", "Name:\tx\n");

    assert_eq!(
        allowed_in(&root.0, 9),
        Err(AffinityError::Unreadable {
            pid: 9,
            reason: "the status has no Cpus_allowed_list line".to_owned(),
        })
    );
}
