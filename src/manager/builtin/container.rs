//! Container images via Docker or Podman, which share a command-line interface.

use crate::exec::which;
use crate::manager::{
    Category, CommandSpec, Manager, Meta, OpKind, Operation, Options, Package, parse,
};

/// Container images managed by a Docker-compatible CLI.
pub(crate) struct Container {
    meta: Meta,
    program: &'static str,
    available: bool,
}

impl Container {
    pub(crate) fn docker() -> Self {
        Self::new("docker", "Docker", which("docker").is_some())
    }

    pub(crate) fn podman() -> Self {
        Self::new("podman", "Podman", which("podman").is_some())
    }

    pub(crate) fn new(program: &'static str, name: &str, available: bool) -> Self {
        Self {
            meta: Meta::new(
                program,
                name,
                "Container images; updating pulls the newest version of each tag",
                Category::Containers,
            ),
            program,
            available,
        }
    }
}

impl Container {
    /// Pulls every tagged image again, carrying on past failures.
    fn pull_all(&self) -> CommandSpec {
        let program = self.program;
        if cfg!(windows) {
            CommandSpec::native_shell(format!(
                "$failed = 0; {program} image ls --format '{{{{.Repository}}}}:{{{{.Tag}}}}' | \
                 Where-Object {{ $_ -notmatch '<none>' }} | \
                 ForEach-Object {{ {program} pull $_; if ($LASTEXITCODE) {{ $failed = 1 }} }}; \
                 exit $failed"
            ))
        } else {
            CommandSpec::shell(format!(
                "{program} image ls --format \"{{{{.Repository}}}}:{{{{.Tag}}}}\" | grep -v \"<none>\" | xargs -r -n1 {program} pull"
            ))
        }
    }
}

impl Manager for Container {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn is_available(&self) -> bool {
        self.available
    }

    fn commands(&self, op: &Operation, opts: &Options) -> Option<Vec<CommandSpec>> {
        let cli = |args: &[&str]| CommandSpec::new(self.program).args(args.iter().copied());
        Some(match op {
            Operation::Search(query) => vec![cli(&[
                "search",
                "--limit",
                "25",
                "--format",
                "{{.Name}}\t{{.StarCount}}\t{{.Description}}",
                query,
            ])],
            Operation::Installed => vec![cli(&[
                "image",
                "ls",
                "--format",
                "{{.Repository}}:{{.Tag}}\t{{.ID}}\t{{.Size}}",
            ])],
            Operation::Upgrade => vec![self.pull_all()],
            Operation::Install(packages) => {
                packages.iter().map(|image| cli(&["pull", image])).collect()
            }
            Operation::Remove(packages) => vec![cli(&["rmi"]).args(packages)],
            Operation::Clean => vec![cli(&["image", "prune"]).arg_if(opts.assume_yes, "-f")],
            Operation::Updates | Operation::Refresh => return None,
        })
    }

    fn parse(&self, kind: OpKind, stdout: &str) -> Vec<Package> {
        parse::tab_rows(stdout)
            .filter(|cols| !cols[0].contains("<none>"))
            .map(|cols| {
                let col = |i: usize| cols.get(i).and_then(|value| parse::text(value));
                match kind {
                    OpKind::Search => {
                        let stars = col(1).map(|stars| format!("★ {stars}"));
                        let description = [stars, col(2)].into_iter().flatten().collect::<Vec<_>>();
                        Package::named(cols[0]).description(parse::text(&description.join(" · ")))
                    }
                    _ => Package::named(cols[0]).version(col(1)).description(col(2)),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::testing::{pkgs, render};

    #[test]
    fn builds_commands() {
        let docker = Container::new("docker", "Docker", true);
        assert_eq!(
            render(
                &docker,
                &Operation::Install(pkgs(&["nginx", "redis:7"])),
                false
            ),
            ["docker pull nginx", "docker pull redis:7"]
        );
        let upgrade = render(&docker, &Operation::Upgrade, false);
        assert!(
            upgrade[0].contains("{{.Repository}}:{{.Tag}}"),
            "{upgrade:?}"
        );
        if cfg!(windows) {
            assert!(
                upgrade[0].contains("ForEach-Object { docker pull $_;"),
                "{upgrade:?}"
            );
        } else {
            assert!(upgrade[0].contains("xargs -r -n1 docker pull"));
        }
        assert_eq!(
            render(&docker, &Operation::Clean, true),
            ["docker image prune -f"]
        );
        assert!(!docker.supports(OpKind::Updates));
    }

    #[test]
    fn parses_images_and_search() {
        let podman = Container::new("podman", "Podman", true);
        let images = podman.parse(
            OpKind::Installed,
            "streamflume/ingest:dev\t93fc552bc9cc\t139MB\n<none>:<none>\tabc\t1MB\n",
        );
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].name, "streamflume/ingest:dev");
        assert_eq!(images[0].description.as_deref(), Some("139MB"));
        let search = podman.parse(OpKind::Search, "nginx\t21438\tOfficial build of Nginx.\n");
        assert_eq!(
            search[0].description.as_deref(),
            Some("★ 21438 · Official build of Nginx.")
        );
    }
}
