use std::time::Duration;

use super::*;
use crate::features::runner::Runner;
use crate::testing::{failures, folder, read_all};

/// Each key of the file `path`, whose text is `text`, as its first and last lines and its target.
fn keys(path: &str, text: &str) -> Vec<(usize, usize, Target)> {
    let lines: Vec<&str> = text.lines().collect();
    runnables(path, &lines).into_iter().map(|r| (r.line, r.end, r.target)).collect()
}

fn plan_target(address: &str) -> Target {
    Target::block(&PLAN, address)
}

#[test]
fn the_tool_is_the_one_whose_registry_the_lock_file_names_or_else_the_first_installed() {
    let path = |names: &[&str]| crate::testing::programs("tools", names).into_os_string();
    let opentofu = r#"provider "registry.opentofu.org/hashicorp/aws" {"#;
    let terraform = r#"provider "registry.terraform.io/hashicorp/aws" {"#;
    let both = format!("{opentofu}\n{terraform}");
    let tool = |names: &[&str], lock: Option<&str>| find(Some(&path(names)), lock);
    assert_eq!(tool(&[], None), None);
    assert_eq!(tool(&["tofu", "terraform"], None), Some("terraform"));
    assert_eq!(tool(&["tofu", "terraform"], Some(opentofu)), Some("tofu"));
    assert_eq!(tool(&["tofu", "terraform"], Some(terraform)), Some("terraform"));
    assert_eq!(tool(&["tofu", "terraform"], Some(&both)), Some("terraform"));
    assert_eq!(tool(&["tofu"], Some(terraform)), Some("tofu"));
    assert_eq!(find(None, None), None);
}

/// Lists the arguments of a plan from `plan` on.
fn planned(targets: &[&str], var_file: Option<&str>) -> String {
    let targets: Vec<String> = targets.iter().map(|t| t.to_string()).collect();
    let (_, args) = plan("tofu", &targets, var_file, true);
    let at = args.iter().position(|a| a == "plan").unwrap();
    args[at..].join(" ")
}

/// A program at `dir/tool` that prints its arguments, and whose plan fails with `error` until it is initialized.
#[cfg(unix)]
fn tool(dir: &Path, error: &str) -> String {
    let tool = dir.join("tool");
    let script = format!(
        "#!/bin/sh\necho \"$@\"\nif [ \"$1\" = init ]; then touch \"{0}/inited\"; exit; fi\n\
         [ -e \"{0}/inited\" ] || {{ echo '{error}' >&2; exit 1; }}\n",
        crate::workspace::paths::native(dir)
    );
    std::fs::write(&tool, script).unwrap();
    let mut permissions = std::fs::metadata(&tool).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(&tool, permissions).unwrap();
    crate::workspace::paths::native(&tool)
}

/// Runs the plan of `tool` in `dir` and returns the output and the success of the plan.
#[cfg(unix)]
fn run(dir: &Path, tool: &str, initialized: bool) -> (String, String, bool) {
    let (program, args) = plan(tool, &["module.vpc".to_string()], None, initialized);
    let out = std::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", dir)
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (text(&out.stdout), text(&out.stderr), out.status.success())
}

#[test]
fn a_plan_targets_its_blocks_waits_on_a_lock_and_passes_a_variables_file() {
    assert_eq!(planned(&[], None), "plan -input=false -lock-timeout=30s");
    assert_eq!(
        planned(&["aws_instance.web"], None),
        "plan -input=false -lock-timeout=30s -target=aws_instance.web"
    );
    assert_eq!(
        planned(
            &["module.a.aws_s3_bucket.b", "module.c.aws_s3_bucket.b"],
            Some("envs/prod.tfvars")
        ),
        "plan -input=false -lock-timeout=30s -target=module.a.aws_s3_bucket.b \
         -target=module.c.aws_s3_bucket.b -var-file=envs/prod.tfvars"
    );
    assert!(passed("prod.tfvars"));
    for name in ["terraform.tfvars", "eu.auto.tfvars", "main.tf"] {
        assert!(!passed(name), "{name}");
    }
}

#[cfg(unix)]
#[test]
fn a_module_without_its_init_is_initialized_before_its_plan() {
    let dir = folder("init", &[]);
    let (out, _, ok) = run(&dir, &tool(&dir, "Error: Module not installed"), false);
    assert!(ok);
    assert_eq!(out, "init -input=false\nplan -input=false -lock-timeout=30s -target=module.vpc\n");
}

#[cfg(unix)]
#[test]
fn a_plan_that_fails_for_want_of_an_init_is_initialized_and_planned_again() {
    let dir = folder("stale", &[]);
    let (out, err, ok) = run(&dir, &tool(&dir, "Error: Module not installed"), true);
    let plan = "plan -input=false -lock-timeout=30s -target=module.vpc";
    assert!(ok);
    assert_eq!(out, format!("{plan}\ninit -input=false\n{plan}\n"));
    assert_eq!(err, "Error: Module not installed\n");
    assert!(std::fs::read_dir(&dir).unwrap().count() == 2, "the file of its errors is removed");
}

#[cfg(unix)]
#[test]
fn a_plan_that_fails_for_another_reason_is_not_planned_again() {
    let dir = folder("invalid", &[]);
    let (out, err, ok) = run(&dir, &tool(&dir, "Error: Unsupported argument"), true);
    assert!(!ok);
    assert_eq!(out, "plan -input=false -lock-timeout=30s -target=module.vpc\n");
    assert_eq!(err, "Error: Unsupported argument\n");
}

#[test]
fn a_child_module_is_called_from_each_root_module_that_calls_it_nearest_first() {
    let files = [
        ("envs/prod/.terraform.lock.hcl", ""),
        ("envs/prod/main.tf", "module \"net\" {\n  source = \"../../modules/net\"\n}\n"),
        ("envs/staging/.terraform.lock.hcl", ""),
        ("envs/staging/main.tf", "module \"vpc\" {\n  source = \"../../modules/vpc\"\n}\n"),
        ("modules/net/main.tf", "module \"vpc\" {\n  source = \"../vpc\"\n}\n"),
        ("modules/vpc/main.tf", "resource \"aws_vpc\" \"main\" {}\n"),
        ("stack/.terraform/modules/modules.json", "{}"),
        (
            "stack/main.tf",
            "module \"app\" { source = \"./app\" }\nmodule \"web\" {\n  source = \"./app\"\n}\n",
        ),
        ("stack/app/main.tf", ""),
        ("lone/main.tf", ""),
    ];
    let top = folder("modules", &files);
    let found = |path: &str| -> Vec<(PathBuf, Vec<String>)> {
        let callers = callers(&top.join(path), &top).into_iter();
        callers.map(|c| (c.root, c.calls)).collect()
    };
    let at = |path: &str, calls: &[&str]| {
        (top.join(path), calls.iter().map(|c| c.to_string()).collect::<Vec<_>>())
    };
    assert_eq!(
        found("modules/vpc"),
        [at("envs/prod", &["module.net.module.vpc"]), at("envs/staging", &["module.vpc"])]
    );
    assert_eq!(found("modules/net"), [at("envs/prod", &["module.net"])]);
    assert_eq!(found("stack/app"), [at("stack", &["module.app", "module.web"])]);
    assert_eq!(found("stack"), []);
    assert_eq!(found("lone"), []);
}

#[test]
fn a_change_inside_a_call_is_read_at_its_address_within_the_called_module() {
    let calls = |calls: &[&str]| calls.iter().map(|c| c.to_string()).collect::<Vec<_>>();
    assert_eq!(inside("aws_vpc.main", &[]), Some("aws_vpc.main"));
    assert_eq!(inside("module.vpc.aws_vpc.main", &calls(&["module.vpc"])), Some("aws_vpc.main"));
    assert_eq!(
        inside(r#"module.vpc["eu"].aws_vpc.main[0]"#, &calls(&["module.vpc"])),
        Some("aws_vpc.main[0]")
    );
    assert_eq!(
        inside("module.net[0].module.vpc.aws_vpc.main", &calls(&["module.net.module.vpc"])),
        Some("aws_vpc.main")
    );
    assert_eq!(
        inside("module.web.aws_vpc.main", &calls(&["module.app", "module.web"])),
        Some("aws_vpc.main")
    );
    assert_eq!(inside("module.vpcs.aws_vpc.main", &calls(&["module.vpc"])), None);
    assert_eq!(inside("aws_vpc.main", &calls(&["module.vpc"])), None);
}

#[test]
fn each_resource_data_source_and_module_has_a_key_and_no_other_block_does() {
    let text = r#"terraform {
  required_version = ">= 1.6"
}

resource "aws_instance" "web" {
  tags = { Name = "web" }
}

data "aws_ami" "ubuntu" {
  most_recent = true
}

module "vpc" {
  source = "./vpc"
}

variable "region" {}
"#;
    assert_eq!(
        keys("infra/main.tf", text),
        [
            (4, 6, plan_target("aws_instance.web")),
            (8, 10, plan_target("data.aws_ami.ubuntu")),
            (12, 14, plan_target("module.vpc")),
        ]
    );
}

#[test]
fn braces_inside_strings_comments_and_heredocs_do_not_end_a_block() {
    let text = r#"resource "aws_iam_policy" "p" {
  name = "a{b"  # }
  /* } */
  policy = <<-EOT
    { "Version": "2012-10-17" }
    }
  EOT
  tags = { for k, v in var.tags : k => "${v}-${k}" }
}
resource "c" "d" {
}
"#;
    assert_eq!(
        keys("main.tf", text),
        [(0, 8, plan_target("aws_iam_policy.p")), (9, 10, plan_target("c.d"))]
    );
}

#[test]
fn a_variables_file_and_a_backup_have_no_keys() {
    assert_eq!(keys("prod.tfvars", "region = \"eu\"\nsize = 2\n"), []);
    assert_eq!(keys("main.tf.bak", "resource \"a\" \"b\" {\n}\n"), []);
    assert_eq!(keys("main.tf~", "locals {}\n"), []);
}

#[test]
fn a_block_whose_labels_are_not_plain_names_has_no_address() {
    assert_eq!(address(r#"resource "aws_instance" "web" {"#).as_deref(), Some("aws_instance.web"));
    assert_eq!(address("module vpc {").as_deref(), Some("module.vpc"));
    assert_eq!(address(r#"resource "a" "${x}" {"#), None);
    assert_eq!(address(r#"provider "aws" {"#), None);
    assert_eq!(address(r#"resource "a" {"#), None);
}

#[test]
fn a_change_is_within_a_block_by_its_instance_or_inside_its_module() {
    assert!(within("aws_instance.web", "aws_instance.web"));
    assert!(within("aws_instance.web[0]", "aws_instance.web"));
    assert!(within(r#"aws_instance.web["a b"]"#, "aws_instance.web"));
    assert!(!within("aws_instance.webs", "aws_instance.web"));
    assert!(!within("aws_instance.web.x", "aws_instance.web"));
    assert!(within("module.vpc.aws_subnet.a", "module.vpc"));
    assert!(within("module.vpc[\"eu\"].aws_subnet.a", "module.vpc"));
    assert!(!within("module.vpcs.aws_subnet.a", "module.vpc"));
    assert!(!within("data.aws_ami.ubuntu", "aws_ami.ubuntu"));
}

#[test]
fn a_plan_is_read_as_a_plan_whether_it_runs_alone_or_after_an_init() {
    let mut results = Results::new(PLAN.reader);
    results.read("Plan: 1 to add, 0 to change, 0 to destroy.");
    assert!(results.planned);
    let labels = [Target::whole(&PLAN), Target::block(&PLAN, "module.vpc")].map(|t| t.label());
    assert_eq!(labels, ["Plan", "Plan module.vpc"]);
}

/// Builds a plan of `target` in `path` that started `after` seconds later than the others would, and said `output`.
fn plan_run(path: &str, target: Target, after: u64, output: &str) -> Ran {
    let path = crate::workspace::FilePath::from(path);
    let mut ran = Ran::failed(crate::document::DocId::default(), &path, target, 0, output);
    ran.started += Duration::from_secs(after);
    ran
}

#[test]
fn a_block_shows_the_latest_plan_of_its_folder_that_planned_it() {
    let module = "  # aws_instance.web[0] will be created\n  # aws_instance.web[1] will be created\n  # module.vpc.aws_subnet.a must be replaced\nPlan: 2 to add, 0 to change, 0 to destroy.";
    let mut runner = Runner::default();
    runner.runs = vec![
        plan_run("infra/main.tf", Target::whole(&PLAN), 0, module),
        plan_run("infra/db.tf", Target::block(&PLAN, "aws_db.x"), 1, "No changes."),
        plan_run("other/main.tf", Target::whole(&PLAN), 2, "No changes."),
    ];
    let planned = |runner: &Runner, path: &str, address: &str| {
        let target = plan_target(address);
        let runnable = Runnable { line: 0, end: 0, target: target.clone() };
        super::planned(runner.covering(path, &target)?, &runnable)
    };
    assert_eq!(
        planned(&runner, "infra/net.tf", "aws_instance.web"),
        Some((RunState::Changed, "2 changes".into()))
    );
    assert_eq!(
        planned(&runner, "infra/net.tf", "module.vpc"),
        Some((RunState::Changed, "It must be replaced".into()))
    );
    assert_eq!(
        planned(&runner, "infra/net.tf", "aws_eip.ip"),
        Some((RunState::Passed, "No changes".into()))
    );
    assert_eq!(
        planned(&runner, "infra/db.tf", "aws_db.x"),
        Some((RunState::Passed, "No changes".into()))
    );
    assert_eq!(planned(&runner, "elsewhere/main.tf", "aws_instance.web"), None);
    runner.runs = vec![plan_run("main.tf", Target::whole(&PLAN), 0, "Error: Bad")];
    assert_eq!(planned(&runner, "main.tf", "a.b"), None);
}

#[test]
fn the_unit_of_a_configuration_or_variables_file_is_its_module() {
    for path in ["main.tf", "prod.tfvars"] {
        assert_eq!(unit(path), Some(Target::whole(&PLAN)), "{path}");
        assert!(Target::whole(&PLAN).drawn());
    }
    assert_eq!(unit("main.tf.bak"), None);
    assert_eq!(Target::whole(&PLAN).unit_label(), "Plan");
}

#[test]
fn a_plan_gives_each_change_by_its_address_and_ends_at_its_summary() {
    let output = "terraform_data.single: Refreshing state... [id=6eb19936]

OpenTofu will perform the following actions:

  # terraform_data.r must be replaced
-/+ resource \"terraform_data\" \"r\" {
      ~ triggers_replace = [
          - \"2026-12-03T19:54:29Z\",
        ] -> (known after apply) # forces replacement
        # (1 unchanged attribute hidden)
    }

  # terraform_data.single will be updated in-place
  ~ resource \"terraform_data\" \"single\" {
      ~ input  = \"x\" -> \"y\"
    }

  # terraform_data.web[1] will be destroyed
  # (because index [1] is out of range for count)
  - resource \"terraform_data\" \"web\" {
    }

  # module.child.terraform_data.inner will be created

Plan: 2 to add, 1 to change, 2 to destroy.";
    let results = read_all(read, output);
    let changes: Vec<(&str, &str)> =
        results.changes.iter().map(|(a, c)| (a.as_str(), c.as_str())).collect();
    assert_eq!(
        changes,
        [
            ("terraform_data.r", "must be replaced"),
            ("terraform_data.single", "will be updated in-place"),
            ("terraform_data.web[1]", "will be destroyed"),
            ("module.child.terraform_data.inner", "will be created"),
        ]
    );
    assert!(results.planned);
    assert_eq!(failures(&results), []);
}

#[test]
fn a_plan_without_changes_ends_and_drift_is_not_a_change() {
    let output = "Note: Objects have changed outside of OpenTofu

  # aws_instance.web has changed
  # aws_s3_bucket.logs has been deleted

No changes. Your infrastructure matches the configuration.";
    let results = read_all(read, output);
    assert!(results.changes.is_empty());
    assert!(results.planned);
}

#[test]
fn a_plan_puts_each_error_on_the_line_that_it_names_and_skips_warnings() {
    let output = "
Error: Invalid expression

  on bad.tf line 7, in variable \"v\":
   7:   default = 3 +
   8: }

Expected the start of an expression, but found an invalid expression token.

Warning: Resource targeting is in effect

  on main.tf line 2:

╷
│ Error: Reference to undeclared resource
│
│   on outputs.tf line 12, in output \"o\":
│   12:   value = terraform_data.missing.id
╵";
    let results = read_all(read, output);
    assert_eq!(
        failures(&results),
        [
            ("bad.tf", 7, "Invalid expression"),
            ("outputs.tf", 12, "Reference to undeclared resource")
        ]
    );
    assert!(!results.planned);
}
