//! Questions to the owner.

use std::io::{BufRead, Write};
use std::str::FromStr;

use anyhow::{Result, ensure};

/// Asks on a terminal, or in a test.
pub struct Prompt<'a> {
    input: &'a mut dyn BufRead,
    output: &'a mut dyn Write,
}

impl<'a> Prompt<'a> {
    pub fn new(input: &'a mut dyn BufRead, output: &'a mut dyn Write) -> Self {
        Self { input, output }
    }

    pub fn say(&mut self, text: &str) -> Result<()> {
        writeln!(self.output, "{text}")?;
        Ok(())
    }

    /// Asks until the answer is valid. An empty answer means the default.
    pub fn ask<T>(&mut self, question: &str, default: Option<&str>) -> Result<T>
    where
        T: FromStr,
        T::Err: std::fmt::Display,
    {
        self.ask_with(question, default, |answer| {
            answer.parse().map_err(|error: T::Err| error.to_string())
        })
    }

    pub fn ask_with<T>(
        &mut self,
        question: &str,
        default: Option<&str>,
        parse: impl Fn(&str) -> Result<T, String>,
    ) -> Result<T> {
        loop {
            match default {
                Some(default) => write!(self.output, "{question} [{default}]: ")?,
                None => write!(self.output, "{question}: ")?,
            }
            self.output.flush()?;
            let mut line = String::new();
            ensure!(self.input.read_line(&mut line)? > 0, "the input has ended");
            let answer = match (line.trim(), default) {
                ("", Some(default)) => default,
                ("", None) => continue,
                (answer, _) => answer,
            };
            match parse(answer) {
                Ok(value) => return Ok(value),
                Err(reason) => self.say(&format!("  {reason}"))?,
            }
        }
    }

    /// Asks for `yes` or `no`. There is no default.
    pub fn confirm(&mut self, question: &str) -> Result<bool> {
        self.ask_with(&format!("{question} (yes/no)"), None, |answer| match answer
            .to_lowercase()
            .as_str()
        {
            "y" | "yes" => Ok(true),
            "n" | "no" => Ok(false),
            _ => Err("Please answer yes or no.".into()),
        })
    }

    /// Asks for one of several options by its number, counted from 0 in the
    /// result.
    pub fn choose(&mut self, question: &str, options: &[String]) -> Result<usize> {
        for (index, option) in options.iter().enumerate() {
            self.say(&format!("  {}. {option}", index + 1))?;
        }
        let count = options.len();
        self.ask_with(question, None, |answer| {
            let number = answer.parse().ok().filter(|n| (1..=count).contains(n));
            let number = number.ok_or(format!("Please enter a number from 1 to {count}."))?;
            Ok(number - 1)
        })
    }
}
