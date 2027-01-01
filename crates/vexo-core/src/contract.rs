use std::time::Duration;

use crate::safety;
use crate::tools;

#[derive(Debug, Clone)]
pub struct VerificationContract {
    pub criteria: Vec<String>,
    pub check_cmd: Option<String>,
    pub check_python: Option<String>,
    pub created_turn: usize,
}

#[derive(Debug, Clone)]
pub struct ContractReport {
    pub all_passed: bool,
    pub exit_code: Option<i32>,
    pub output: String,
    pub formatted_comparison: String,
}

pub fn has_executable_check(contract: &VerificationContract) -> bool {
    contract
        .check_cmd
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || contract
            .check_python
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
}

pub async fn run_contract(contract: &VerificationContract) -> ContractReport {
    let mut parts: Vec<String> = Vec::new();
    let mut all_passed = true;
    let mut final_exit: Option<i32> = None;

    if !has_executable_check(contract) {
        all_passed = false;
        parts.push(
            "contract has no executable check_cmd or check_python; nothing was verified"
                .to_string(),
        );
    }

    if let Some(cmd) = contract
        .check_cmd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if safety::classify_command(cmd) == vexo_protocol::RiskLevel::Blocked {
            all_passed = false;
            final_exit = None;
            parts.push("check_cmd blocked by safety policy".to_string());
        } else {
            match tools::run_shell_command(cmd, 120).await {
                Ok(res) => {
                    let ok = res.exit_code == Some(0) && !res.timed_out;
                    if !ok {
                        all_passed = false;
                    }
                    final_exit = res.exit_code;
                    parts.push(format!(
                        "check_cmd exit={:?} timed_out={}\n{}",
                        res.exit_code, res.timed_out, res.output
                    ));
                }
                Err(err) => {
                    all_passed = false;
                    parts.push(format!("check_cmd failed to run: {err}"));
                }
            }
        }
    }

    if let Some(py) = contract
        .check_python
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let fut = tokio::process::Command::new("python3")
            .arg("-c")
            .arg(py)
            .output();
        match tokio::time::timeout(Duration::from_secs(120), fut).await {
            Ok(Ok(out)) => {
                let code = out.status.code();
                let ok = out.status.success();
                if !ok {
                    all_passed = false;
                }
                if final_exit.is_none() {
                    final_exit = code;
                }
                let mut combined = String::from_utf8_lossy(&out.stdout).to_string();
                let stderr = String::from_utf8_lossy(&out.stderr);
                if !stderr.is_empty() {
                    if !combined.is_empty() && !combined.ends_with('\n') {
                        combined.push('\n');
                    }
                    combined.push_str(&stderr);
                }
                parts.push(format!("check_python exit={:?}\n{}", code, combined));
            }
            Ok(Err(err)) => {
                all_passed = false;
                parts.push(format!("check_python failed to run: {err}"));
            }
            Err(_) => {
                all_passed = false;
                parts.push("check_python timed out after 120s".to_string());
            }
        }
    }

    let output = parts.join("\n---\n");
    let mut formatted = String::new();
    formatted.push_str("[Verification Contract Check]\n");
    for (i, c) in contract.criteria.iter().enumerate() {
        formatted.push_str(&format!("  {}. {}\n", i + 1, c));
    }
    formatted.push_str(&format!(
        "Result: {}\n",
        if all_passed { "PASS" } else { "FAIL" }
    ));
    if !output.trim().is_empty() {
        let tail: String = output
            .lines()
            .rev()
            .take(25)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        formatted.push_str(&tail);
        if !formatted.ends_with('\n') {
            formatted.push('\n');
        }
    }

    ContractReport {
        all_passed,
        exit_code: final_exit,
        output,
        formatted_comparison: formatted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn passing_and_failing_contracts_report_accurately() {
        let passing = VerificationContract {
            criteria: vec!["echo prints OK".to_string()],
            check_cmd: Some("echo OK && test 1 -eq 1".to_string()),
            check_python: Some("assert 2 + 2 == 4".to_string()),
            created_turn: 0,
        };
        let rep = run_contract(&passing).await;
        assert!(rep.all_passed);
        assert_eq!(rep.exit_code, Some(0));
        assert!(rep.formatted_comparison.contains("Result: PASS"));
        assert!(rep.formatted_comparison.contains("echo prints OK"));

        let failing = VerificationContract {
            criteria: vec!["must fail check".to_string()],
            check_cmd: Some("echo broken && exit 2".to_string()),
            check_python: None,
            created_turn: 0,
        };
        let rep2 = run_contract(&failing).await;
        assert!(!rep2.all_passed);
        assert_eq!(rep2.exit_code, Some(2));
        assert!(rep2.formatted_comparison.contains("Result: FAIL"));
        assert!(rep2.formatted_comparison.contains("broken"));
    }

    #[tokio::test]
    async fn contract_without_executable_check_cannot_pass_vacuously() {
        let empty = VerificationContract {
            criteria: vec!["tests pass".to_string()],
            check_cmd: None,
            check_python: Some("   ".to_string()),
            created_turn: 0,
        };
        assert!(!has_executable_check(&empty));
        let rep = run_contract(&empty).await;
        assert!(!rep.all_passed);
        assert!(rep.formatted_comparison.contains("Result: FAIL"));
        assert!(rep.formatted_comparison.contains("nothing was verified"));
    }

    #[tokio::test]
    async fn blocks_dangerous_contract_check_cmd() {
        let bad = VerificationContract {
            criteria: vec!["dangerous".to_string()],
            check_cmd: Some("rm -rf /".to_string()),
            check_python: None,
            created_turn: 0,
        };
        let rep = run_contract(&bad).await;
        assert!(!rep.all_passed);
        assert!(rep.output.contains("blocked"));
    }
}
