module.exports = Chart.DatasetController.extend({
  update: function(reset) {
    this.updateElements(reset);
  },

  setHoverStyle: function(arc) {
    var model = arc._model;
    model.backgroundColor = helpers.getHoverColor(model.backgroundColor);
  },

  removeHoverStyle: function(arc) {
    Chart.DatasetController.prototype.removeHoverStyle.call(this, arc);
  }
});
