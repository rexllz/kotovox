//! Exercise CLI behaviour without a dictionary or language model.

#[test]
fn a_consumer_can_close_the_output_pipe_early() {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_kotovox"))
        .arg("--help")
        .stdout(writer)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
}
