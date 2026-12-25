"""The one exception the tool reports to its user as a plain message."""


class ReleaseError(Exception):
    """The request cannot be carried out. The text is meant for a person."""
