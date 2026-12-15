module.exports = Chart.DatasetController.extend({
  update: function(reset) {
    this.updateElements(reset);
  },

  removeHoverStyle: function(arc) {
    Chart.DatasetController.prototype.removeHoverStyle.call(this, arc);
  }
});
