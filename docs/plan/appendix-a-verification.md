# Appendix A. What is confirmed and what was not checked

**Confirmed by reading (sources are in [Appendix B](appendix-b-sources.md) and in the repositories):**

- The existence and general content of the standards used: RFC 8949, TUF, the KERI specification, the MASQUE draft on UDP binding. Their names and purposes were checked. Detailed conformance of the proposed solutions to these documents is a task of P0.
- The facts about an existing Hub in [Appendix D](appendix-d-migration.md) were obtained by reading the documentation and part of the source code of one existing catalog system. It is used as an example and is not named in this document.

**Not checked and not claimed:**

- No Crustline component has been implemented. No test from section [16](16-testing.md) and no PoC experiment has been carried out. All numbers in sections [12.4](12-usability.md#124-minimum-resource-requirements), 14 and [15.3](15-roadmap.md#153-stages) are design estimates and targets.
- The existing code was not run, its tests were not executed, its performance was not measured.
- The repositories of the existing project's launcher, website and panel were not studied.
- The cryptographic schemes of profile B and of section [6.4](06-players.md#64-advanced-profile-p6-only-after-the-audit) have not been analyzed. They are marked as candidates.
- The suitability of the listed tunnel protocols for game traffic was not measured.
- The achievability of reproducible builds for all platforms was not checked.
- Information about third-party projects from web search was obtained at the level of titles and abstracts and is marked in the text as assumptions.

**What was done while preparing revision 2.1:**

- The model of the synchronization rules was run on 100,000 adversarial histories for each of four variants of the rules. The result and its limitations are given in [4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories). The model is in `model/sync_model.py` and is run with the command from [4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories). This is a check of the document's rules, not of the system.
- An automated check of the document: every reference of the form "section.subsection" points to an existing heading; every identifier of a test, scenario, threat, question or task mentioned in the text is defined in a table; the number of code block fence lines is even. The check was done by a script during proofreading and does not replace test R13-1.
- A search for terms of the components excluded by finding 1 of the first audit through the whole text of revision 2.1: no matches.

**About revision 2.2.** No new measurements were made while preparing revision 2.2. The measurements and information from other people's publications that the changes refer to (differences between Ed25519 libraries, the volume of a Hub's disk writes, network behavior, properties of Windows calls) are taken from the files `tech/01`–`04`. The same files state that none of this has been tried on real Windows, Docker, game engines or Russian networks. The model of [4.9a](04-synchronization.md#49a-checking-the-properties-on-adversarial-histories) was not rerun after the change to the record hash and the change log: these changes do not affect the rules it contains, and it has no change log or cursors.

**Not checked additionally in revision 2.1:** the feasibility of atomically replacing the launch program on all platforms ([9.11a](09-updates.md#911a-updating-the-updater-the-launch-program-and-emergency-recovery)), the suitability of the tunnel candidates for TCP and UDP ([5.4](05-discovery-and-visibility.md#54-protected-mode)), the downtime during migration ([9.10](09-updates.md#910-atomic-installation-and-recovery-after-a-failure)), the values of the signature thresholds ([9.6](09-updates.md#96-channels-thresholds-and-release-types)).

**How to read the labels.** [FACT] means checked by reading a source. [DECISION] means a design choice of this document. [ASSUMPTION] means an unchecked estimate or supposition that must be confirmed at the stated stage.

---

Previous: [19. Governance, licensing and the right to fork](19-governance.md) · [Plan index](README.md) · Next: [Appendix B. Sources](appendix-b-sources.md)
