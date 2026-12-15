from dataclasses import dataclass


@dataclass
class Settings:
    host: str = "localhost"
    port: int = 8080

    def url(self):
        return f"http://{self.host}:{self.port}"
