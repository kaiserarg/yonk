import React from "react";
import PropTypes from "prop-types";

export function Alert({ message }) {
  return (
    <div role="alert" className="alert">
      <strong>{message}</strong>
    </div>
  );
}

Alert.propTypes = {
  message: PropTypes.string.isRequired,
  level: PropTypes.oneOf(["info", "error"]),
};
