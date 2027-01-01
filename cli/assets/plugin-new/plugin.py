"""What else a plugin can add: https://getservo.dev/reference/harness-plugins/"""

import asyncio
from pathlib import Path

from servo_agent_plugin_sdk import join_session, tool


# A command in the model's shell. Each parameter is a flag.
@tool(name="count-words", reads=True)
def count_words(file: str) -> dict:
    """Count the words of a file"""
    return {"file": file, "words": len(Path(file).read_text().split())}


async def main() -> None:
    session = await join_session(about="Counts words", tools=[count_words])
    await session.closed()


asyncio.run(main())
