from ostrel.testkit import sdk_name


def test_the_testkit_sees_the_runtime_it_is_built_on() -> None:
    assert sdk_name() == "ostrel-python"
