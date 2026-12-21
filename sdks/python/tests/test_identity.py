import ostrel


def test_the_runtime_names_itself_ostrel_python_on_the_wire() -> None:
    assert ostrel.SDK_NAME == "ostrel-python"
